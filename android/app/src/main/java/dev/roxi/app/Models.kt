package dev.roxi.app

data class Node(
    val name:String="",val host:String="",val port:String="443",val password:String="",
    val sni:String="",val pin:String="",val obfs:String="",val ca:String="",
    val up:String="", val down:String=""
)
enum class Mode(val title:String){ RULE("按规则"), GLOBAL("全局代理"), DIRECT("全部直连") }
enum class Status { STOPPED, STARTING, RUNNING, STOPPING }
enum class NodeHealth(val label:String) {
    CHECKING("正在验证"), AVAILABLE("已连接"), UNREACHABLE("节点不可用"),
    CURRENT_ONLY("已连接，新建握手失败"), CHECK_FAILED("检测失败"),
    NO_NETWORK("等待网络"), DIRECT("直连中"), UNCHECKED("未检测")
}
internal fun initialHealth(online:Boolean,mode:Mode)=when {
    !online->NodeHealth.NO_NETWORK
    mode==Mode.DIRECT->NodeHealth.DIRECT
    else->NodeHealth.CHECKING
}
internal fun NodeHealth.afterHandshake(success:Boolean?,fresh:Boolean=true)=when {
    this==NodeHealth.NO_NETWORK || this==NodeHealth.DIRECT->this
    success==null->NodeHealth.CHECK_FAILED
    !success->NodeHealth.UNREACHABLE
    !fresh->NodeHealth.CURRENT_ONLY
    else->NodeHealth.AVAILABLE
}
data class Rule(val value:String, val proxy:Boolean, val isApp:Boolean=false,val enabled:Boolean=true)
data class AppItem(val name:String,val pkg:String)
data class Bytes(val up:Long=0,val down:Long=0)
data class Totals(val proxy:Bytes=Bytes(),val direct:Bytes=Bytes(),val other:Bytes=Bytes())
data class Flow(val id:String,val target:String,val app:String,val network:String,val exit:String,val rule:String,val up:Long,val down:Long,
                val active:Boolean,val durationMs:Long=-1,val failure:String="",val epoch:Long=0,
                val attempts:Int=1,val ruleType:String="",val dialEpoch:Long=0)
data class UiState(
    val node: Node?=null, val mode:Mode=Mode.RULE, val status:Status=Status.STOPPED,
    val rules:List<Rule> = emptyList(), val apps:List<AppItem> = emptyList(),val appsLoaded:Boolean=false,
    val speed:Bytes=Bytes(),val session:Totals=Totals(),val month:Totals=Totals(),val total:Totals=Totals(),
    val flows:List<Flow> = emptyList(),val adaptive:List<String> = emptyList(),
    val latency:String="—",val exitDelay:String="—", val testing:Boolean=false,
    val version:String="内置",val updating:Boolean=false,
    val draft:ImportedNode?=null,val readingCa:Boolean=false,val message:String="",
    val backups:List<Node> = emptyList(),val autoSwitch:Boolean=false,
    val serverRevision:Long=0,val serverResult:ServerResult?=null,
    val health:NodeHealth=NodeHealth.CHECKING,val ruleResult:RuleResult?=null,
    val probes:Boolean=true,val recover:Boolean=false,val events:List<TimelineItem> = emptyList(),
    val diagnosis:Diagnosis=Diagnosis(),val preview:Preview?=null,val ruleStatus:String=""
)
data class RuleResult(val edit:Cmd.EditRule,val saved:Boolean)
class ImportedNode(val node:Node)
data class ServerResult(val ticket:Any,val saved:Boolean)
sealed interface Cmd {
    enum class Panel:Cmd { BASIC, FLOWS, ADAPTIVE }
    data object Toggle:Cmd
    data class ChangeMode(val mode:Mode):Cmd
    sealed class ServerChange(val revision:Long):Cmd { val ticket=Any() }
    class Save(val node:Node,val original:Node?,val start:Boolean,revision:Long):ServerChange(revision)
    class SelectServer(val target:Node,revision:Long):ServerChange(revision)
    class DeleteServer(val target:Node,revision:Long):ServerChange(revision)
    class AutoSwitch(val enabled:Boolean,revision:Long):ServerChange(revision)
    data object ImportYaml:Cmd
    data object ImportLink:Cmd
    data object ScanQr:Cmd
    data object CancelImport:Cmd
    data class ImportCa(val node:Node):Cmd
    class ClearDraft(val imported:ImportedNode):Cmd
    data class EnableRule(val rule:Rule,val enabled:Boolean):Cmd
    class EditRule(val original:Rule?,val replacement:Rule?):Cmd
    data object Update:Cmd
    data object Test:Cmd
    data class Probes(val enabled:Boolean):Cmd
    data class Recover(val enabled:Boolean):Cmd
    data class PreviewDomain(val host:String):Cmd
    data object ClearEvents:Cmd
    data object Apps:Cmd
    data object Dismiss:Cmd
    data object ClearFlows:Cmd
}

// Apply the intent on the core thread's current list, never an old UI snapshot.
internal fun List<Rule>.toggle(cmd:Cmd.EnableRule):List<Rule> {
    val index=indexOfFirst{it===cmd.rule}.takeIf{it>=0}
        ?:indexOf(cmd.rule).takeIf{it>=0}
        ?:indices.singleOrNull{get(it).copy(enabled=cmd.rule.enabled)==cmd.rule}
        ?:-1
    checkUser(index>=0,"规则已变更")
    return toMutableList().also{it[index]=it[index].copy(enabled=cmd.enabled)}
}

internal fun List<Rule>.edit(cmd:Cmd.EditRule):List<Rule> = toMutableList().apply {
    if(cmd.original==null){
        add(requireNotNull(cmd.replacement))
    }else{
        val index=indexOfFirst{it===cmd.original}.takeIf{it>=0}?:indexOf(cmd.original)
        checkUser(index>=0,"规则已变更")
        if(cmd.replacement==null)removeAt(index) else set(index,cmd.replacement)
    }
}
