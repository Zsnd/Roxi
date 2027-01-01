package dev.roxi.app

import android.annotation.SuppressLint
import android.app.Application
import android.content.Intent
import android.os.Handler
import android.os.Looper
import android.widget.Toast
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
    internal val recovery by lazy{recoveryStore(this){
        state.update{it.copy(recover=false,message="自动恢复设置保存失败，请检查 VPN 授权")}
        record(Event.RESTORE_FAILED)
    }}
    private val settings by lazy{getSharedPreferences("preferences",MODE_PRIVATE)}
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
                state.update{it.copy(node=profile.node,backups=profile.backups,autoSwitch=profile.autoSwitch,
                    mode=profile.mode,rules=profile.rules,version=snapshot.title,
                    probes=settings.getBoolean("probes",true),recover=recovery.state.enabled,
                    ruleStatus="已通过关键域名校验",total=counts.total,month=counts.month)}
                runCatching{RefreshJob.schedule(this)}
            }catch(e:Throwable){
                android.util.Log.e("Roxi","initialization: "+e.javaClass.simpleName)
                error("本地配置读取失败")
            }
        }
    }

    fun error(msg:String){state.update{it.copy(message=msg)}}
    internal fun record(event:Event){
        val item=TimelineItem(android.os.SystemClock.elapsedRealtime(),event)
        state.update{it.copy(events=it.events.addEvent(item))}
    }

    fun resume(){
        visible=true
        core.execute{
            if(!ready)return@execute
            counts.roll()
            state.update{it.copy(month=counts.month)}
            runtime.refreshDisplay()
            refresh(false)
        }
    }

    private fun change(next:Profile,selection:Event?=null){
        Policy.lines(Mode.RULE,next.rules)
        val previous=profile
        if(previous==next)return
        runtime.cancelFailover()
        val update=commitProfile(previous,next,{profile=it},{kind->
            runtime.closeTester()
            if(kind==ProfileUpdate.RULES)runtime.refreshRules() else runtime.reload()
        },{vault.write("profile",Profiles.encode(it))},{runtime.tunnel?.let{runtime.stop(it)}})
        val serversChanged=previous.node!=next.node || previous.backups!=next.backups || previous.autoSwitch!=next.autoSwitch
        val replaced=update==ProfileUpdate.RELOAD && previous.node!=next.node
        state.update{it.copy(node=next.node,backups=next.backups,autoSwitch=next.autoSwitch,
            serverRevision=if(serversChanged)it.serverRevision+1 else it.serverRevision,
            rules=next.rules,mode=next.mode,
            latency=if(replaced)"—" else it.latency,
            diagnosis=if(replaced && !it.testing)Diagnosis() else it.diagnosis,
            preview=if(update==ProfileUpdate.STORAGE)it.preview else null,
            exitDelay=if(replaced)"—" else it.exitDelay)}
        when(update){
            ProfileUpdate.RULES->record(Event.MANUAL)
            ProfileUpdate.RELOAD->record(selection?:Event.CONFIG)
            ProfileUpdate.STORAGE->Unit
        }
        if(selection!=null && replaced){
            if(visible)error(selection.label)
            else main.post{Toast.makeText(this,selection.label,Toast.LENGTH_SHORT).show()}
        }
    }

    // Only the core executor may commit a successfully authenticated candidate.
    internal fun switchAutomatically(expected:Profile,target:Node):Boolean {
        val current=state.value
        if(expected!==profile || !expected.autoSwitch || !current.probes || expected.mode==Mode.DIRECT ||
            current.status!=Status.RUNNING || runtime.tunnel?.ending!=false || expected.backups.none{it===target})return false
        return runCatching {
            val cmd=Cmd.SelectServer(target,current.serverRevision)
            change(expected.changeServer(cmd,current),Event.SERVER_FAILOVER)
        }.isSuccess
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
                    var applied=false
                    try{
                        snapshot=fetched.getOrThrow()
                        if(old!=snapshot && profile.mode==Mode.RULE){
                            runtime.refreshRules()
                            applied=true
                        }
                        files.activate(snapshot,old)
                        state.update{it.copy(version=snapshot.title,ruleStatus="已通过关键域名校验",preview=null)}
                        record(Event.RULE_OK)
                        if(manual)error(if(old==snapshot)"已是最新" else "规则已更新")
                    }catch(_:Throwable){
                        if(old!=snapshot){
                            snapshot=old
                            if(applied)runCatching{runtime.refreshRules()}.onFailure{runtime.tunnel?.let{runtime.stop(it)}}
                        }
                        state.update{it.copy(ruleStatus="更新失败，已保留原规则")}
                        record(Event.RULE_FAILED)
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

    fun connect(service:Tunnel,restoring:Boolean)=core.execute{
        if(!ready||service.ending){recovery.stop();runtime.stop(service);return@execute}
        try{
            runtime.startVpn(service,true,restoring)
            if(!restoring)recovery.started()
            if(service.ending)recovery.stop()
            record(if(restoring)Event.RESTORED else Event.START)
            refresh(false)
        }catch(e:Throwable){
            recovery.stop()
            if(restoring)record(Event.RESTORE_FAILED)
            android.util.Log.e("Roxi","start: "+e.javaClass.simpleName)
            runtime.stop(service,(e as? UserError)?.message?:"启动失败，请检查配置")
        }
    }
    fun disconnect(service:Tunnel)=core.execute{runtime.stop(service)}
    fun permitted(){
        if(state.value.status!=Status.STOPPED || state.value.node==null)return
        state.update{it.copy(status=Status.STARTING)}
        try { startForegroundService(Intent(this,Tunnel::class.java).setAction(Recovery.START)) }
        catch(_:Exception){state.update{it.copy(status=Status.STOPPED,message="无法启动 VPN 服务")}}
    }

    internal val imports=ImportWorker(io,{ result->
        result.onSuccess{node->state.update{it.copy(draft=ImportedNode(node),readingCa=false)}}
            .onFailure{cause->
                val message=(cause as? UserError)?.message?:"无法导入，请检查配置"
                state.update{it.copy(readingCa=false,message=if(it.readingCa)"$message，证书未更改" else message)}
            }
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

    @SuppressLint("UseKtx") // Propagate a failed durable write to the user.
    private fun setProbes(enabled:Boolean) {
        checkUser(settings.edit().putBoolean("probes",enabled).commit(),"设置保存失败")
        runtime.probes(enabled)
    }

    fun send(cmd:Cmd,requestVpn:()->Unit) {
        core.execute {
            try{
                checkUser(ready || cmd==Cmd.Dismiss || cmd is Cmd.ClearDraft,"本地配置暂不可用")
                when(cmd){
                    is Cmd.Panel->runtime.display(cmd)
                    Cmd.Toggle->when(state.value.status){
                        Status.RUNNING->runtime.tunnel?.let{recovery.stop();runtime.stop(it)}
                        Status.STOPPED->main.post(requestVpn)
                        else->Unit
                    }
                    is Cmd.ServerChange->{
                        val next=profile.changeServer(cmd,state.value)
                        change(next,if(cmd is Cmd.SelectServer)Event.SERVER_SELECTED else null)
                        state.update{it.copy(serverResult=ServerResult(cmd.ticket,true))}
                        if(cmd is Cmd.Save && cmd.start && runtime.tunnel==null)main.post(requestVpn)
                    }
                    is Cmd.ChangeMode->change(profile.copy(mode=cmd.mode))
                    is Cmd.EnableRule->change(profile.copy(rules=profile.rules.toggle(cmd)))
                    is Cmd.EditRule->{
                        change(profile.copy(rules=profile.rules.edit(cmd)))
                        state.update{it.copy(ruleResult=RuleResult(cmd,true))}
                    }
                    Cmd.Update->refresh(true)
                    Cmd.Test->runtime.measure(manual=true)
                    is Cmd.Probes->setProbes(cmd.enabled)
                    is Cmd.Recover->{
                        val active=runtime.tunnel?.ending==false
                        checkUser(recovery.enable(cmd.enabled,active),"设置保存失败")
                        state.update{it.copy(recover=cmd.enabled)}
                        if(active && runtime.tunnel?.ending==true)recovery.stop()
                        else if(active)startService(Intent(this,Tunnel::class.java).setAction(Recovery.POLICY))
                    }
                    is Cmd.PreviewDomain->runtime.preview(cmd.host)
                    Cmd.ClearEvents->state.update{it.copy(events=emptyList())}
                    Cmd.Apps->apps()
                    Cmd.ClearFlows->runtime.clearFlows()
                    Cmd.Dismiss->state.update{it.copy(message="")}
                    is Cmd.ClearDraft->state.update{if(it.draft===cmd.imported)it.copy(draft=null) else it}
                    Cmd.ScanQr->Unit
                    else->Unit
                }
            }catch(e:Throwable){
                if(cmd is Cmd.ServerChange)state.update{it.copy(serverResult=ServerResult(cmd.ticket,false))}
                if(cmd is Cmd.EditRule)state.update{it.copy(ruleResult=RuleResult(cmd,false))}
                android.util.Log.w("Roxi","operation: "+e.javaClass.simpleName)
                error((e as? UserError)?.message?:"操作失败，请检查配置")
            }
        }
    }
}
