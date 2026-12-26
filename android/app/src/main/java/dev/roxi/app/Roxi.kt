package dev.roxi.app

import android.app.Application
import android.content.Intent
import android.os.Handler
import android.os.Looper
import java.io.File
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update

class Roxi:Application(){
    val state=MutableStateFlow(UiState())
    val core=ScheduledThreadPoolExecutor(1).apply{removeOnCancelPolicy=true}
    val io=Executors.newFixedThreadPool(5)
    private val main=Handler(Looper.getMainLooper())
    val vault by lazy{Vault(this)}
    val files by lazy{RuleFiles(this,File(noBackupFilesDir,"core"))}
    lateinit var snapshot:Snapshot
        private set
    internal lateinit var traffic:TrafficStore
        private set
    val counts get()=traffic.counts
    var profile=Profile()
        private set
    private val runtime=Runtime(this)
    private var ready=false
    @Volatile var visible=false
    private var networkCheck:java.util.concurrent.ScheduledFuture<*>?=null

    override fun onCreate(){
        super.onCreate()
        core.execute{
            try {
                bootstrap(this,vault)
                profile=vault.read("profile")?.let{Profiles.decode(it)}?:Profile()
                traffic=TrafficStore({vault.read("traffic")},{vault.write("traffic",it)},vault::isolateTraffic,::error)
                snapshot=files.load()
                ready=true
                state.update{it.copy(node=profile.node,mode=profile.mode,rules=profile.rules,version=snapshot.title,
                    total=counts.total,month=counts.month)}
                runCatching{RefreshJob.schedule(this)}
            }catch(e:Throwable){
                android.util.Log.e("Roxi","initialization: "+e.javaClass.simpleName)
                error("本地配置读取失败")
            }
        }
    }

    fun error(msg:String){state.update{it.copy(message=msg)}}

    fun resume(){
        visible=true
        core.execute{
            if(!ready)return@execute
            counts.roll()
            state.update{it.copy(month=counts.month)}
            refresh(false)
        }
    }

    private fun change(next:Profile,saved:Boolean){
        Policy.lines(Mode.RULE,next.rules)
        val previous=profile
        val changed=next!=previous
        if(changed){
            runtime.closeTester()
            profile=next
            try{
                runtime.reload()
                vault.write("profile",Profiles.encode(next))
            }catch(e:Throwable){
                profile=previous
                runCatching{runtime.reload()}.onFailure{runtime.tunnel?.let{runtime.stop(it)}}
                throw e
            }
        }
        state.update{ it.copy(node=next.node,rules=next.rules,mode=next.mode,saved=it.saved+if(saved)1 else 0,
            latency=if(previous.node!=next.node)"—" else it.latency,
            exitDelay=if(previous.node!=next.node)"—" else it.exitDelay)}
    }

    fun refresh(manual:Boolean,complete:()->Unit={}){
        core.execute{
            if(!ready || state.value.updating || (!manual&&!files.due())){
                complete()
                return@execute
            }
            state.update{it.copy(updating=true)}
            io.execute{
                val fetched=runCatching{files.fetch()}
                core.execute{
                    val old=snapshot
                    try{
                        snapshot=fetched.getOrThrow()
                        if(old!=snapshot && profile.mode==Mode.RULE)runtime.reload()
                        files.activate(snapshot,old)
                        state.update{it.copy(version=snapshot.title)}
                        if(manual)error(if(old==snapshot)"已是最新" else "规则已更新")
                    }catch(_:Throwable){
                        if(old!=snapshot){
                            snapshot=old
                            if(profile.mode==Mode.RULE)runCatching{runtime.reload()}.onFailure{runtime.tunnel?.let{runtime.stop(it)}}
                        }
                        if(manual)error("更新失败，保留原规则")
                    }finally{
                        state.update{it.copy(updating=false)}
                        complete()
                    }
                }
            }
        }
    }

    fun networkChanged(service:Tunnel)=core.execute{
        networkCheck?.cancel(false)
        networkCheck=core.schedule({runtime.changed(service)},450,TimeUnit.MILLISECONDS)
    }

    fun connect(service:Tunnel)=core.execute{
        if(!ready||service.ending){runtime.stop(service);return@execute}
        try{
            runtime.startVpn(service,true)
            refresh(false)
        }catch(e:Throwable){
            android.util.Log.e("Roxi","start: "+e.javaClass.simpleName)
            runtime.stop(service,(e as? UserError)?.message?:"启动失败，请检查配置")
        }
    }
    fun disconnect(service:Tunnel)=core.execute{runtime.stop(service)}
    fun permitted(){
        if(state.value.status!=Status.STOPPED || state.value.node==null)return
        state.update{it.copy(status=Status.STARTING)}
        try { startForegroundService(Intent(this,Tunnel::class.java)) }
        catch(_:Exception){state.update{it.copy(status=Status.STOPPED,message="无法启动 VPN 服务")}}
    }

    internal val imports=ImportWorker(io,{ result->
        result.onSuccess{node->state.update{it.copy(draft=node)}}
            .onFailure{error((it as? UserError)?.message?:"无法导入，请检查配置")}
    })

    private fun apps()=io.execute{
        val entries=runCatching{
            val intent=Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
            packageManager.queryIntentActivities(intent,0).asSequence().filter{it.activityInfo.packageName!=packageName}
                .map{AppItem(it.loadLabel(packageManager).toString(),it.activityInfo.packageName)}
                .distinctBy{it.pkg}.sortedBy{it.name.lowercase()}.toList()
        }.getOrDefault(emptyList())
        state.update{it.copy(apps=entries,appsLoaded=true)}
    }

    fun send(cmd:Cmd,requestVpn:()->Unit) {
        core.execute {
            if(!ready && cmd!=Cmd.Dismiss){error("本地配置暂不可用");return@execute}
            try{
                when(cmd){
                    Cmd.Toggle->when(state.value.status){
                        Status.RUNNING->runtime.tunnel?.let{runtime.stop(it)}
                        Status.STOPPED->main.post(requestVpn)
                        else->Unit
                    }
                    is Cmd.Save->{
                        change(profile.copy(node=Profiles.validate(cmd.node)),true)
                        if(cmd.start && runtime.tunnel==null)main.post(requestVpn)
                    }
                    is Cmd.ChangeMode->change(profile.copy(mode=cmd.mode),false)
                    is Cmd.EnableRule->change(profile.copy(rules=profile.rules.toggle(cmd)),false)
                    is Cmd.EditRule->{
                        change(profile.copy(rules=profile.rules.edit(cmd)),false)
                        state.update{it.copy(ruleResult=RuleResult(cmd,true))}
                    }
                    Cmd.Update->refresh(true)
                    Cmd.Test->runtime.measure()
                    Cmd.Apps->apps()
                    Cmd.ClearFlows->state.update{it.copy(flows=it.flows.filter{row->row.active})}
                    Cmd.Dismiss->state.update{it.copy(message="")}
                    Cmd.ClearDraft->state.update{it.copy(draft=null)}
                    else->Unit
                }
            }catch(e:Throwable){
                if(cmd is Cmd.EditRule)state.update{it.copy(ruleResult=RuleResult(cmd,false))}
                android.util.Log.w("Roxi","operation: "+e.javaClass.simpleName)
                error((e as? UserError)?.message?:"操作失败，请检查配置")
            }
        }
    }
}
