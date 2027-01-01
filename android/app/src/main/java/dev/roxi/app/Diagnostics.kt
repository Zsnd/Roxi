package dev.roxi.app

import java.net.IDN
import java.time.LocalDate
import org.json.JSONArray
import org.json.JSONObject

// Keep free-form strings, connection details and error payloads out of the timeline.
enum class Event(val label:String) {
    START("VPN 已启动"), STOP("VPN 已停止"), RESTORED("已自动恢复 VPN"), RESTORE_FAILED("自动恢复未成功"),
    NETWORK("网络路径变化，重新加载"), DNS("已更新 DNS"), DNS_FAILED("DNS 更新失败，沿用原配置"),
    RULE_OK("规则检查通过"), RULE_FAILED("规则更新失败，已保留原规则"),
    CONFIG("已更新服务器或模式"), MANUAL("已更新手动规则"), PROBES_ON("主动探测已开启"), PROBES_OFF("主动探测已关闭"),
    SERVER_SELECTED("已手动切换服务器"), SERVER_FAILOVER("当前服务器不可用，已自动切换到备用服务器"),
    TRY_BACKUPS("正在验证备用服务器"), BACKUPS_FAILED("未找到通过认证的备用服务器"),
    SWITCH_FAILED("自动切换服务器失败"),
    RECONNECTED("原连接失效，已自动切换到新连接"), FRESH_FAILED("新建握手失败，保留当前连接"),
    CHECK_FAILED("无法读取节点检测结果"), RECOVERED("节点连接恢复"), FRESH_RECOVERED("新建握手恢复"),
    HANDSHAKE_FAILED("当前连接和新建握手均失败"), EXIT_FAILED("出口检测失败"), BACKUP("备用站检测通过"), TEST_OK("出口检测通过"),
    DNS_TEST_FAILED("代理 DNS 检测失败"), FLOW_FAILED("有连接未成功"), IPV6_TIMEOUT("IPv6 直连超时")
}
data class TimelineItem(val elapsedMs:Long,val event:Event){
    fun age(now:Long):String {
        val seconds=(now-elapsedMs).coerceAtLeast(0)/1000
        return when {
            seconds<60->"$seconds 秒前"
            seconds<3600->"${seconds/60} 分钟前"
            seconds<86400->"${seconds/3600} 小时前"
            else->"${seconds/86400} 天前"
        }
    }
}
internal fun List<TimelineItem>.addEvent(item:TimelineItem)=(listOf(item)+this).take(60)
internal fun ruleVersion(version:String)=when {
    version=="内置" || version.matches(Regex("[a-f0-9]{8}"))->version
    version.matches(Regex("[0-9]{4}-[0-9]{2}-[0-9]{2}"))->
        runCatching{LocalDate.parse(version).toString()}.getOrDefault("未知")
    else->"未知"
}
internal fun UiState.timelineReport(now:Long)=buildString {
    append("当前规则 ").append(ruleVersion(version))
    for(item in events)append('\n').append(item.age(now)).append("  ").append(item.event.label)
}

data class Diagnosis(val network:String="—",val ping:String="—",val handshake:String="—",
                     val dns:String="—",val primary:String="—",val backup:String="—",val session:String="—")

// A successful fresh probe alone does not mean the running tunnel adopted it.
internal class Hy2Health(reply:JSONObject) {
    private val current=reply.get("current") as Boolean
    val fresh=reply.get("fresh") as Boolean
    val reconnected=reply.get("reconnected") as Boolean
    private val freshMs=when(val duration=reply.get("fresh_ms")){
        is Int->duration.toLong()
        is Long->duration
        else->error("Invalid handshake duration")
    }
    init {
        require(reconnected==(!current && fresh))
        require(freshMs>=0)
    }
    val usable=current || reconnected
    val session=when {
        reconnected->"已自动重连"
        current->"可用"
        else->"失败"
    }
    val handshake=if(fresh)"${freshMs.coerceAtLeast(1)} ms" else "失败"
    fun event(previous:NodeHealth):Event?=when {
        reconnected->Event.RECONNECTED
        !usable->Event.HANDSHAKE_FAILED
        !fresh->if(previous==NodeHealth.CURRENT_ONLY)null else Event.FRESH_FAILED
        previous==NodeHealth.CURRENT_ONLY->Event.FRESH_RECOVERED
        previous==NodeHealth.UNREACHABLE->Event.RECOVERED
        else->null
    }
}

// The exit test may be cancelled after the health result has been published.
internal fun Hy2Health?.retainedExitDelay(previous:String)=
    if(this!=null && usable && !reconnected)previous else "—"

internal fun Hy2Health?.exitResult(primary:String?,backup:String)=when {
    this==null->"未检测"
    !usable->"未连接"
    primary!=null->primary
    backup=="未检测"->"失败"
    else->backup
}

internal fun Hy2Health?.testError()=when {
    this==null->Event.CHECK_FAILED.label
    !usable->"节点连接失败，请检查网络或配置"
    else->null
}

data class Preview(val input:String,val candidates:List<String>,val proxy:Boolean,val adaptive:Boolean)

internal fun UiState.withFreshDns()=copy(
    testing=false,diagnosis=Diagnosis(),latency="—",exitDelay="—",
    health=when(health){
        NodeHealth.DIRECT,NodeHealth.NO_NETWORK->health
        else->NodeHealth.UNCHECKED
    }
)

// Only a literal TCP destination proves which address family was attempted.
// A timeout alone says nothing about the viability of the rest of IPv6.
internal fun closedEvent(rows:JSONArray):Event? {
    var failure=false
    for(i in 0 until rows.length()){
        val row=rows.optJSONObject(i)?:continue
        val code=row.optString("failure")
        if(code.isBlank())continue
        failure=true
        if(code!="timeout" || row.optJSONArray("chains")?.optString(0)!="DIRECT")continue
        val m=row.optJSONObject("metadata")?:continue
        val ip=m.optString("destinationIP")
        if(m.optString("type")=="Tun" && m.optString("network").equals("tcp",true) &&
            m.optString("dnsMode")=="normal" && m.optString("host").isEmpty() &&
            ':' in ip && '.' !in ip && !ip.startsWith("::ffff:",true))return Event.IPV6_TIMEOUT
    }
    return if(failure)Event.FLOW_FAILED else null
}

internal fun previewHost(input:String):String {
    val host=runCatching{IDN.toASCII(input.trim().removeSuffix("."),IDN.USE_STD3_ASCII_RULES).lowercase()}.getOrDefault("")
    checkUser(host.length in 1..253 && host.substringAfterLast('.').any{it in 'a'..'z'} &&
        host.split('.').all{it.length in 1..63},"请输入域名，无需协议、端口或路径")
    return host
}

internal fun parsePreview(input:String,result:JSONObject):Preview {
    val matches=result.getJSONArray("matches")
    val labels=List(matches.length()){i->
        val parts=matches.getString(i).split(',')
        val payload=parts[1]
        val label=when(parts.first()){
            "MATCH"->"默认出口"
            "RULE-SET"->Policy.sources.firstOrNull{it.id==payload}?.title?:payload
            "DOMAIN-SUFFIX"->"域名后缀 · $payload"
            "DOMAIN-WILDCARD"->"通配符 · $payload"
            else->"精确域名 · $payload"
        }
        label+if(parts.last()=="HY2")" · 代理" else " · 直连"
    }
    return Preview(input,labels,result.getString("exit")=="HY2",result.optBoolean("adaptive"))
}

internal fun hasDnsAnswer(reply:JSONObject):Boolean {
    val answers=reply.optJSONArray("Answer")?:return false
    return reply.optInt("Status",-1)==0 &&
        (0 until answers.length()).any{answers.optJSONObject(it)?.optInt("type")==1}
}
