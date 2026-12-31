package dev.roxi.app

import org.json.JSONArray
import org.json.JSONObject
import java.time.YearMonth
import java.util.Locale

// A bad archive must not block profile loading. If preservation fails,
// keep collecting in RAM and never overwrite the original ciphertext.
internal class TrafficStore(
    load:()->String?, private val save:(String)->Unit, quarantine:()->Boolean,
    private val warn:(String)->Unit
) {
    private var writable=true
    private var retryAt=0L
    private var reported=false
    val counts=try {
        Counters(load())
    } catch (_:Exception) {
        writable=runCatching { quarantine() }.getOrDefault(false)
        warn(if(writable)"历史流量记录已隔离" else "流量记录暂时只保存在内存中")
        Counters()
    }
    fun persist(now:Long,force:Boolean=false) {
        if(!writable || !counts.dirty || (!force && now<retryAt))return
        retryAt=now+15000
        try {
            save(counts.encode())
            counts.saved()
            reported=false
        }catch(_:Exception){
            if(!reported)warn("流量统计保存失败")
            reported=true
        }
    }
}

private operator fun Bytes.plus(b:Bytes)=Bytes(Math.addExact(up,b.up),Math.addExact(down,b.down))
private operator fun Bytes.minus(b:Bytes)=Bytes(up-b.up,down-b.down)
private operator fun Totals.plus(b:Totals)=Totals(proxy+b.proxy,direct+b.direct,other+b.other)
private operator fun Totals.minus(b:Totals)=Totals(proxy-b.proxy,direct-b.direct,other-b.other)
private fun Totals.combined()=proxy+direct+other
private fun Totals.valid()=listOf(proxy,direct,other).all{it.up>=0&&it.down>=0}
private fun Totals.json()=JSONArray(listOf(proxy.up,proxy.down,direct.up,direct.down,other.up,other.down))
private fun readTotals(arr:JSONArray):Totals {
    fun pair(n:Int)=Bytes(arr.getLong(n),arr.getLong(n+1))
    return Totals(pair(0),pair(2),pair(4)).also{require(it.valid())}
}

class Counters(raw:String?=null) {
    var month=Totals()
        private set
    var total=Totals()
        private set
    var session=Totals()
        private set
    var speed=Bytes()
        private set
    private var key=YearMonth.now().toString()
    private var last=Totals()
    private var lastMs=0L
    var dirty=false
        private set

    init {
        if(raw!=null) {
            val obj=JSONObject(raw)
            total=readTotals(obj.getJSONArray("total"))
            if(key==obj.getString("period"))month=readTotals(obj.getJSONArray("month"))
            require((total-month).valid())
        }
    }
    fun encode()=JSONObject().put("total",total.json()).put("month",month.json()).put("period",key).toString()
    fun saved(){ dirty=false }
    fun roll(period:String=YearMonth.now().toString()) {
        if(period!=key){ key=period; month=Totals();dirty=true }
    }
    fun reset(start:Long, fresh:Boolean) {
        if(fresh)session=Totals()
        last=Totals();lastMs=start;speed=Bytes()
    }
    fun observe(json:JSONObject,nowMs:Long,period:String=YearMonth.now().toString()) {
        fun bytes(prefix:String):Bytes {
            val up=if(prefix.isEmpty())"uploadTotal" else prefix+"UploadTotal"
            val down=if(prefix.isEmpty())"downloadTotal" else prefix+"DownloadTotal"
            return Bytes(json.getLong(up),json.getLong(down))
        }
        update(bytes(""),bytes("proxy"),bytes("direct"),nowMs,period)
    }
    fun observe(totals:LongArray,nowMs:Long,period:String=YearMonth.now().toString()) {
        // JNI returns three upload/download pairs and the unread close count.
        require(totals.size==7 && totals.all{it>=0})
        update(Bytes(totals[0],totals[1]),Bytes(totals[2],totals[3]),Bytes(totals[4],totals[5]),nowMs,period)
    }
    private fun update(all:Bytes,p:Bytes,d:Bytes,nowMs:Long,period:String) {
        require(all.up>=p.up && all.down>=p.down)
        val current=Totals(p,d,all-p-d)
        require(current.valid())
        roll(period)
        val delta=(current-last).let{if(it.valid())it else current}
        val duration=(nowMs-lastMs).coerceAtLeast(1)
        val added=delta.combined()
        speed=Bytes(added.up*1000/duration,added.down*1000/duration)
        if(added.up!=0L || added.down!=0L){
            session+=delta;month+=delta;total+=delta;dirty=true
        }
        last=current; lastMs=nowMs
    }
}

internal fun failureLabel(code:String)=when(code){
    ""->""
    "timeout"->"连接超时"
    "dns"->"DNS 解析失败"
    "refused"->"连接被拒绝"
    "reset"->"连接被重置"
    "unreachable"->"网络不可达"
    "tls"->"TLS 握手失败"
    "canceled"->"已取消"
    else->"连接失败"
}

private fun flows(rows:JSONArray?,live:Boolean,epoch:Long,open:Map<String,Flow>):Map<String,Flow> {
    val result=LinkedHashMap<String,Flow>()
    if(rows==null)return result
    for(i in 0 until rows.length()){
        val v=rows.optJSONObject(i)?:continue
        val m=v.optJSONObject("metadata")?:continue
        if(m.optString("type").equals("Inner",true))continue
        val host=m.optString("host").ifEmpty {m.optString("destinationIP")}
        val target=(if(':' in host)"[$host]" else host)+":"+m.optString("destinationPort")
        val app=m.optString("process").ifEmpty{m.optString("processPath")}.ifEmpty{"未知"}
        val exit=when(v.optJSONArray("chains")?.optString(0)){"HY2"->"代理";"DIRECT"->"直连";else->"其他"}
        val payload=v.optString("rulePayload")
        val rule=when(v.optString("rule")){
            "RuleSet"->Policy.sources.firstOrNull{it.id==payload}?.title?:payload
            "Match"->if(payload=="roxi-adaptive")"自适应直连" else "默认出口"
            "Process","ProcessName"->"应用 · $payload"
            else->payload.ifEmpty{"其他"}
        }
        val id=v.optString("id")
        if(id.isEmpty())continue
        result[id]=Flow(id,target,app,m.optString("network").uppercase(Locale.ROOT),exit,rule,v.optLong("upload"),v.optLong("download"),
            live,v.optLong("durationMs",-1),failureLabel(v.optString("failure")),open[id]?.epoch?:epoch,
            ruleType=v.optString("rule"),dialEpoch=v.optLong("dialEpoch"))
    }
    return result
}

private fun Flow.repeats(other:Flow)=failure.isNotEmpty() && failure==other.failure &&
    epoch==other.epoch && dialEpoch==other.dialEpoch && target==other.target && app==other.app && network==other.network &&
    exit==other.exit && rule==other.rule && ruleType==other.ruleType

fun recent(json:JSONObject,history:List<Flow>,epoch:Long=0):List<Flow> {
    // Keep the original policy epoch for sockets that outlive a hot update.
    val open=history.filter{it.active}.associateBy{it.id}
    val active=flows(json.optJSONArray("connections"),true,epoch,open)
    val closed=flows(json.optJSONArray("closed"),false,epoch,open)
    val live=active.values.filterNot{it.id in closed}
    val ended=closed.values.asSequence()+history.asSequence().filter{it.id !in active && it.id !in closed}
    return combineFlows(live,ended)
}

// A background drain contains no active snapshot. Only explicit closes retire a socket.
internal fun mergeClosed(closed:JSONArray,history:List<Flow>,epoch:Long):List<Flow> {
    if(closed.length()==0)return history
    val known=history.associateBy{it.id}
    val updates=flows(closed,false,epoch,known)
    if(updates.isEmpty())return history
    val live=history.filter{it.active && it.id !in updates}
    val ended=updates.values.asSequence()+history.asSequence().filter{!it.active && it.id !in updates}
    return combineFlows(live,ended)
}

private fun combineFlows(live:List<Flow>,ended:Sequence<Flow>):List<Flow> {
    val groups=mutableListOf<Flow>()
    for(row in ended){
        val latest=groups.lastOrNull()
        if(latest!=null && latest.repeats(row)){
            groups[groups.lastIndex]=latest.copy(attempts=latest.attempts+row.attempts)
        }else{
            if(groups.size==80)break
            groups.add(if(row.active)row.copy(active=false) else row)
        }
    }
    return (live+groups).take(400)
}
