package dev.roxi.app

import android.os.SystemClock
import android.util.Log
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject

internal class SessionMonitor(private val traffic:TrafficStore) {
    private var failures=0
    fun poll(now:Long, sample:()->Unit):Boolean {
        try {
            sample()
            failures=0
        }catch(_:Exception){
            if(++failures>=5)return false
        }
        // Persistence failures never affect the core's health counter.
        traffic.persist(now)
        return true
    }
}

// Consume the core's closed queue and account for the last interval before
// clearing the UI. On a failed drain keep the visible history for a retry.
internal fun clearRecent(state:MutableStateFlow<UiState>,drain:()->Unit){
    checkUser(runCatching(drain).isSuccess,"无法清空连接记录，请稍后重试")
    state.update{it.copy(flows=it.flows.filter{row->row.active})}
}

// An omitted live list in a compact sample does not mean every socket closed.
// Keep background history on the core executor until the UI needs it.
internal class SessionSampler(
    private val counts:Counters,
    private val state:MutableStateFlow<UiState>,
    private val record:(Event)->Unit,
    private val stats:()->LongArray?={Native.pollStats()},
    private val closed:()->ByteArray?={Native.drainClosed()}
) {
    private var pending:List<Flow>?=null
    private fun note(rows:JSONArray){
        val event=closedEvent(rows)?:return
        if(state.value.events.firstOrNull()?.event!=event)record(event)
    }
    fun sample(panel:Cmd.Panel?,epoch:Long,now:Long,full:()->JSONObject){
        // A saturated ring may have overwritten a close. Reconcile once so
        // stale active IDs cannot crowd out newer events when we resume.
        val totals=if(panel==Cmd.Panel.FLOWS)null else checkNotNull(stats())
        if(totals==null || totals[6]>=128){
            val json=full()
            counts.observe(json,now)
            pending=recent(json,pending?:state.value.flows,epoch)
            json.optJSONArray("closed")?.let(::note)
        }else{
            counts.observe(totals,now)
            if(totals[6]>0){
                val rows=JSONArray(checkNotNull(closed()).decodeToString())
                pending=mergeClosed(rows,pending?:state.value.flows,epoch)
                note(rows)
            }
        }
        if(panel!=null)publish()
    }
    // A failed final full read must not discard already drained history.
    fun publish(){
        state.update{it.copy(speed=counts.speed,total=counts.total,session=counts.session,month=counts.month,
            flows=pending?:it.flows)}
        pending=null
    }
}

// Accessed only from Roxi's serialized executor. HTTP checks run separately.
class Runtime(private val app:Roxi) {
    private val state=app.state
    private val io=app.io
    private val core=app.core
    private val counts get()=app.counts
    var tunnel:Tunnel?=null
        private set
    private var live:LocalApi?=null
    private var tester:LocalApi?=null
    private var adaptive:AdaptiveSession?=null
    private var link=Uplink(null,emptyList(),"offline")
    private var lastTest=0L
    private lateinit var monitor:SessionMonitor
    private lateinit var sampler:SessionSampler
    private var panel=Cmd.Panel.BASIC
    private var adaptiveErrors=0
    @Volatile private var testEpoch=0L
    private var autoTesting=false
    private var flowEpoch=0L
    private var poll:java.util.concurrent.ScheduledFuture<*>?=null

    private fun start(net:Uplink,service:Tunnel?):LocalApi {
        val api=LocalApi()
        val cfg=Policy.config(app.profile,app.snapshot.folder,api.port,api.token,net.dns,net.directIpv4Only).toString()
        val err=Native.start(cfg,app.files.home.absolutePath,service?.attach(net.network)?:-1)
        checkUser(err.isEmpty(),err)
        return api
    }

    fun startVpn(service:Tunnel,fresh:Boolean,restoring:Boolean=false){
        closeTester()
        tunnel=service
        Native.service=service
        link=service.physicalUplink()
        if(fresh && !restoring)checkUser(link.network!=null,"请连接网络")
        val api=start(link,service)
        live=api
        flowEpoch++
        counts.reset(SystemClock.elapsedRealtime(),fresh)
        monitor=SessionMonitor(app.traffic)
        sampler=SessionSampler(counts,state,app::record)
        openLab()
        val health=initialHealth(link.network!=null,app.profile.mode).let{
            if(!state.value.probes && it==NodeHealth.CHECKING)NodeHealth.UNCHECKED else it
        }
        state.update{it.copy(status=Status.RUNNING,health=health,session=counts.session,speed=Bytes(),
            diagnosis=Diagnosis(),preview=null,flows=if(fresh)emptyList() else it.flows)}
        schedule(api,750)
        if(state.value.probes && app.profile.mode!=Mode.DIRECT && link.network!=null)measure()
        else state.update{it.copy(latency="—",exitDelay="—")}
    }

    private fun openLab(){
        val api=live?:return
        if(!state.value.probes || app.profile.mode!=Mode.RULE || link.network==null || adaptive!=null)return
        adaptiveErrors=0
        runCatching {
            val node=requireNotNull(app.profile.node)
            val scope=listOf(node.host,node.port,node.sni,link.scope).joinToString("|")
            val lab=AdaptiveSession(api,io,app.vault,scope,link.epoch)
            adaptive=lab
            val rows=lab.begin()
            state.update{it.copy(adaptive=rows)}
        }.onFailure{closeLab();app.error("自适应分流暂不可用")}
    }

    private fun closeLab(){
        adaptive?.let{runCatching{it.close()}}
        adaptive=null
        if(live!=null)Native.suspendAdaptive()
        state.update{it.copy(adaptive=emptyList(),preview=null)}
    }

    fun probes(enabled:Boolean){
        if(enabled==state.value.probes)return
        nextFlowEpoch()
        state.update{it.copy(probes=enabled,preview=null)}
        if(enabled){
            openLab()
            if(live!=null && app.profile.mode!=Mode.DIRECT && link.network!=null)measure()
        }else{
            if(autoTesting){
                testEpoch++
                autoTesting=false
                state.update{it.copy(testing=false,diagnosis=Diagnosis())}
            }
            state.update{it.copy(health=if(it.health==NodeHealth.CHECKING)NodeHealth.UNCHECKED else it.health)}
            closeLab()
        }
        app.record(if(enabled)Event.PROBES_ON else Event.PROBES_OFF)
    }

    fun refreshRules(){
        if(live==null || app.profile.mode!=Mode.RULE)return
        val rules=Policy.routing(app.profile,app.snapshot.folder).toString()
        nextFlowEpoch()
        closeLab()
        try{checkUser(Native.updateRules(rules),"规则校验失败，已保留原规则")}
        finally{openLab()}
    }

    fun preview(input:String){
        state.update{it.copy(preview=null)}
        if(input.isBlank())return
        val api=live
        checkUser(api!=null && app.profile.mode==Mode.RULE,"请先开启按规则模式的 VPN")
        val payload=JSONObject().put("host",previewHost(input))
        val result=parsePreview(input,JSONObject(requireNotNull(api).call("proxies/HY2/rule-preview","POST",payload.toString())))
        state.update{it.copy(preview=result)}
    }

    fun reload(){
        val service=tunnel?:return
        if(service.ending)return
        state.update{it.copy(status=Status.STARTING)}
        closeCore(reloading=true)
        startVpn(service,false)
    }

    fun changed(service:Tunnel){
        if(tunnel!==service||service.ending)return
        val next=service.physicalUplink()
        when(link.changeTo(next)){
            LinkChange.NONE->return
            LinkChange.NETWORK->{
                app.record(Event.NETWORK)
                runCatching {reload()}.onFailure {stop(service,"网络切换失败，请重新启动")}
            }
            LinkChange.DNS->{
                nextFlowEpoch()
                closeLab()
                if(runCatching{Native.updateDNS(JSONArray(Policy.physicalDns(next.dns)).toString())}.getOrDefault(false)){
                    link=next
                    // The native resolver lets in-flight requests finish on
                    // their original servers. Discard those diagnostic results.
                    testEpoch++
                    val retry=autoTesting
                    autoTesting=false
                    state.update{it.withFreshDns()}
                    app.record(Event.DNS)
                    if(retry)measure()
                }else{
                    app.error("DNS 更新失败，沿用原配置")
                    app.record(Event.DNS_FAILED)
                }
                openLab()
            }
        }
    }

    private fun nextFlowEpoch(){
        live?.let{runCatching{sample(it)}}
        flowEpoch++
    }

    fun clearFlows()=clearRecent(state){live?.let(::sample)}

    private fun schedule(api:LocalApi,delay:Long){
        poll?.cancel(false)
        poll=core.scheduleWithFixedDelay({tick(api)},delay,1000,TimeUnit.MILLISECONDS)
    }

    fun display(next:Cmd.Panel){
        if(panel==next)return
        panel=next
        if(next!=Cmd.Panel.BASIC)refreshDisplay()
    }

    fun refreshDisplay(){
        if(app.visible)live?.let{schedule(it,0)}
    }

    private fun sample(api:LocalApi,detail:Cmd.Panel?=Cmd.Panel.FLOWS){
        sampler.sample(detail,flowEpoch,SystemClock.elapsedRealtime()){
            JSONObject(api.call("connections?drain=true"))
        }
    }

    private fun tick(api:LocalApi){
        if(api!==live)return
        val detail=panel.takeIf{app.visible}
        if(!monitor.poll(SystemClock.elapsedRealtime()){sample(api,detail)}){
            tunnel?.let{stop(it,"无法读取核心状态")}
            return
        }
        adaptive?.let { lab->
            try {
                val showRows=detail==Cmd.Panel.ADAPTIVE
                val rows=lab.tick(showRows)
                if(showRows)state.update{it.copy(adaptive=rows)}
                adaptiveErrors=0
            }catch(e:Exception){
                if(++adaptiveErrors==3){
                    Log.w("Roxi","adaptive unavailable: "+e.javaClass.simpleName)
                    app.error("自适应分流暂不可用")
                }
            }
        }
        if(state.value.probes && link.network!=null && app.profile.mode!=Mode.DIRECT &&
            SystemClock.elapsedRealtime()-lastTest>=90000 && app.visible)measure()
    }

    private fun closeCore(reloading:Boolean=false){
        poll?.cancel(false)
        poll=null
        testEpoch++
        autoTesting=false
        closeLab()
        val active=live!=null
        live?.let{api->
            runCatching{sample(api)}.onFailure{sampler.publish()}
            live=null
        }
        if(active && reloading) Native.pauseForReload()
        else if(!reloading && tester==null && tunnel!=null) Native.stop()
        if(active)app.traffic.persist(SystemClock.elapsedRealtime(),force=true)
        state.update{it.copy(speed=Bytes(),testing=false,diagnosis=if(it.testing)Diagnosis() else it.diagnosis,
            adaptive=emptyList(),flows=it.flows.map{row->row.copy(active=false)})}
    }

    fun stop(service:Tunnel,msg:String?=null){
        if(tunnel==null||tunnel===service){
            state.update{it.copy(status=Status.STOPPING)}
            closeCore()
            Native.service=null
            tunnel=null
            if(msg!=null)app.recovery.stop()
            app.record(Event.STOP)
            state.update{it.copy(status=Status.STOPPED,message=msg?:it.message)}
        }
        service.finish()
    }

    fun closeTester(){
        if(tester!=null) {
            testEpoch++
            tester=null
            Native.stop()
            state.update{it.copy(testing=false,diagnosis=Diagnosis())}
        }
    }

    fun measure(manual:Boolean=false){
        val node=app.profile.node?:return
        if(state.value.testing || (!manual && !state.value.probes))return
        val net=if(live!=null)link else app.uplink()
        if(net.network==null){
            state.update{it.copy(diagnosis=Diagnosis(network="无可用网络"))}
            if(manual)app.error("请连接网络")
            return
        }
        val api=live?:start(net,null).also{tester=it}
        val test=++testEpoch
        autoTesting=!manual
        val testDns=manual && api===live && app.profile.mode!=Mode.DIRECT
        lastTest=SystemClock.elapsedRealtime()
        val started=Diagnosis(network=if(net.directIpv4Only)"直连仅 IPv4" else "可用",ping="检测中",handshake="检测中")
        state.update{it.copy(testing=true,diagnosis=started)}
        val ping=io.submit<String>{if(test==testEpoch)runCatching{nodePing(net,node)}.getOrDefault("不可测") else "—"}
        io.execute {
            if(test!=testEpoch)return@execute
            val begin=SystemClock.elapsedRealtime()
            val handshake=runCatching{api.call("proxies/HY2/handshake","POST",timeout=10500)}.isSuccess
            val elapsed=(SystemClock.elapsedRealtime()-begin).coerceAtLeast(1)
            if(test!=testEpoch)return@execute
            val status=started.copy(handshake=if(handshake)"$elapsed ms" else "失败",
                dns=if(!testDns)"未检测" else if(handshake)"检测中" else "跳过",
                primary=if(handshake)"检测中" else "跳过")
            state.update{if(test==testEpoch)it.copy(diagnosis=status) else it}
            val dns=if(testDns && handshake)runCatching{
                hasDnsAnswer(JSONObject(api.call("dns/query?name=www.google.com&type=A",timeout=6500)))
            }.getOrDefault(false) else null
            if(test!=testEpoch)return@execute
            val primary=if(handshake)runCatching{api.exitDelay()}.getOrNull() else null
            val backup=if(manual && handshake && primary==null && test==testEpoch)
                runCatching{api.exitDelay(backup=true)}.getOrDefault("失败") else "未检测"
            val exit=primary?:if(!handshake)"未连接" else if(backup=="未检测")"失败" else backup
            val ms=runCatching{ping.get(3,TimeUnit.SECONDS)}.getOrDefault("不可测")
            core.execute{
                if(test==testEpoch && (api===live||api===tester)){
                    autoTesting=false
                    if(api===tester)closeTester()
                    val result=status.copy(ping=ms,dns=when(dns){true->"通过";false->"失败";null->status.dns},
                        primary=primary?:if(handshake)"失败" else "跳过",backup=backup)
                    state.update{it.copy(latency=ms,exitDelay=exit,testing=false,diagnosis=result,
                        health=if(api===live)it.health.afterHandshake(handshake) else it.health)}
                    if(dns==false)app.record(Event.DNS_TEST_FAILED)
                    app.record(when {
                        !handshake->Event.HANDSHAKE_FAILED
                        primary!=null->Event.TEST_OK
                        exit=="失败"->Event.EXIT_FAILED
                        else->Event.BACKUP
                    })
                    if(!handshake && api!==live)app.error("节点连接失败，请检查网络或配置")
                }
            }
        }
    }
}
