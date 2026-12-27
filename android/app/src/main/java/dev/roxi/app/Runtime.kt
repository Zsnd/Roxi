package dev.roxi.app

import android.os.SystemClock
import android.util.Log
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.flow.update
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
    private var adaptiveErrors=0
    private var poll:java.util.concurrent.ScheduledFuture<*>?=null

    private fun start(net:Uplink,service:Tunnel?):LocalApi {
        val api=LocalApi()
        val cfg=Policy.config(app.profile,app.snapshot.folder,api.port,api.token,net.dns,net.directIpv4Only).toString()
        val err=Native.start(cfg,app.files.home.absolutePath,service?.attach(net.network)?:-1)
        checkUser(err.isEmpty(),err)
        return api
    }

    fun startVpn(service:Tunnel,fresh:Boolean){
        closeTester()
        tunnel=service
        Native.service=service
        link=service.physicalUplink()
        if(fresh)checkUser(link.network!=null,"请连接网络")
        val api=start(link,service)
        live=api
        counts.reset(SystemClock.elapsedRealtime(),fresh)
        monitor=SessionMonitor(app.traffic)
        adaptiveErrors=0
        if(app.profile.mode==Mode.RULE && link.network!=null) {
            val node=requireNotNull(app.profile.node)
            val scope=listOf(node.host,node.port,node.sni,link.scope).joinToString("|")
            val lab=AdaptiveSession(api,io,app.vault,scope,link.epoch)
            adaptive=lab
            val rows=lab.begin()
            state.update{it.copy(adaptive=rows)}
        }
        val health=initialHealth(link.network!=null,app.profile.mode)
        state.update{it.copy(status=Status.RUNNING,health=health,session=counts.session,speed=Bytes(),
            flows=if(fresh)emptyList() else it.flows)}
        poll=core.scheduleWithFixedDelay({ tick(api) },750,1000,TimeUnit.MILLISECONDS)
        if(app.profile.mode!=Mode.DIRECT && link.network!=null)measure()
        else state.update{it.copy(latency="—",exitDelay="—")}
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
        if(service.physicalUplink()!=link) {
            runCatching {reload()}.onFailure {stop(service,"网络切换失败，请重新启动")}
        }
    }

    private fun sample(api:LocalApi){
        val json=JSONObject(api.call("connections"))
        val now=SystemClock.elapsedRealtime()
        counts.observe(json,now)
        val rows=recent(json,state.value.flows)
        state.update{it.copy(speed=counts.speed,total=counts.total,session=counts.session,month=counts.month,flows=rows)}
    }

    private fun tick(api:LocalApi){
        if(api!==live)return
        if(!monitor.poll(SystemClock.elapsedRealtime()){sample(api)}){
            tunnel?.let{stop(it,"无法读取核心状态")}
            return
        }
        adaptive?.let { lab->
            try {
                val rows=lab.tick()
                state.update{it.copy(adaptive=rows)}
                adaptiveErrors=0
            }catch(e:Exception){
                if(++adaptiveErrors==3){
                    Log.w("Roxi","adaptive unavailable: "+e.javaClass.simpleName)
                    app.error("自适应分流暂不可用")
                }
            }
        }
        if(link.network!=null && app.profile.mode!=Mode.DIRECT &&
            SystemClock.elapsedRealtime()-lastTest>=90000 && app.visible)measure()
    }

    private fun closeCore(reloading:Boolean=false){
        poll?.cancel(false)
        poll=null
        adaptive?.let{runCatching{it.close()}}
        adaptive=null
        val active=live!=null
        live?.let{api->
            runCatching{sample(api)}
            live=null
        }
        if(active && reloading) Native.pauseForReload()
        else if(!reloading && tester==null && tunnel!=null) Native.stop()
        if(active)app.traffic.persist(SystemClock.elapsedRealtime(),force=true)
        state.update{it.copy(speed=Bytes(),testing=false,adaptive=emptyList(),flows=it.flows.map{row->row.copy(active=false)})}
    }

    fun stop(service:Tunnel,msg:String?=null){
        if(tunnel==null||tunnel===service){
            state.update{it.copy(status=Status.STOPPING)}
            closeCore()
            Native.service=null
            tunnel=null
            state.update{it.copy(status=Status.STOPPED,message=msg?:it.message)}
        }
        service.finish()
    }

    fun closeTester(){
        if(tester!=null) {
            tester=null
            Native.stop()
            state.update{it.copy(testing=false)}
        }
    }

    fun measure(){
        val node=app.profile.node?:return
        if(state.value.testing)return
        val net=if(live!=null)link else app.uplink()
        val api=live?:start(net,null).also{tester=it}
        lastTest=SystemClock.elapsedRealtime()
        state.update{it.copy(testing=true)}
        val ping=io.submit<String>{runCatching{nodePing(net,node)}.getOrDefault("不可测")}
        io.execute {
            val handshake=runCatching{api.call("proxies/HY2/handshake","POST",timeout=10500)}.isSuccess
            val exit=if(handshake)runCatching{api.exitDelay()}.getOrDefault("失败") else "未连接"
            val ms=runCatching{ping.get(3,TimeUnit.SECONDS)}.getOrDefault("不可测")
            core.execute{
                if(api===live||api===tester){
                    if(api===tester)closeTester()
                    state.update{it.copy(latency=ms,exitDelay=exit,testing=false,
                        health=if(api===live)it.health.afterHandshake(handshake) else it.health)}
                    if(!handshake && api!==live)app.error("节点连接失败，请检查网络或配置")
                }
            }
        }
    }
}
