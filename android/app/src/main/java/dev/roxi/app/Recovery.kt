package dev.roxi.app

import android.annotation.SuppressLint
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.NetworkCapabilities

// Only user-initiated sessions may be recovered. Sparse state, no node data.
internal data class RecoveryIntent(val enabled:Boolean=false,val wanted:Boolean=false,
                                   val attempts:Int=0,val since:Long=0L) {
    fun afterStart()=RecoveryIntent(enabled,enabled)
    fun stopped()=RecoveryIntent(enabled)
    fun claim(now:Long):RecoveryIntent? {
        if(!enabled || !wanted)return null
        if(attempts==0 || now<since || now-since>=600_000L)return copy(attempts=1,since=now)
        return if(attempts<3)copy(attempts=attempts+1) else null
    }
}

// prepare() may displace a previously authorized VPN. Never use it as a
// permission probe. Check every visible network, including the active one.
internal fun <N:Any> allPhysical(active:N?,networks:Collection<N>,physical:(N)->Boolean?):Boolean {
    val candidates=networks.toMutableSet()
    if(active!=null)candidates.add(active)
    return candidates.isNotEmpty() && candidates.all{physical(it)==true}
}

@Suppress("DEPRECATION")
internal fun Context.onlyPhysicalNetworks():Boolean {
    val cm=getSystemService(ConnectivityManager::class.java)
    val active=cm.activeNetwork
    return allPhysical(active,cm.allNetworks.asList()) { network->
        cm.getNetworkCapabilities(network)?.let{c->
            c.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN) && !c.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
        }
    } && cm.activeNetwork==active
}

@SuppressLint("UseKtx") // Only a durable attempt may authorize recovery.
internal fun recoveryStore(context:Context,onFailure:()->Unit):Recovery {
    val name="vpn_recovery"
    fun prefs()=context.getSharedPreferences(name,Context.MODE_PRIVATE)
    val initial=prefs().let{RecoveryIntent(it.getBoolean("enabled",false),it.getBoolean("wanted",false),
        it.getInt("tries",0),it.getLong("since",0))}
    return Recovery(initial,{s->
        prefs().edit().putBoolean("enabled",s.enabled).putBoolean("wanted",s.wanted)
            .putInt("tries",s.attempts).putLong("since",s.since).commit()
    },{
        // A failed commit may leave the previous wanted=true on disk.
        // Drop just this preference file, independent of node data.
        runCatching { context.deleteSharedPreferences(name) }
        onFailure()
    })
}

internal class Recovery(initial:RecoveryIntent,private val save:(RecoveryIntent)->Boolean,
                        private val invalidate:()->Unit){
    @Volatile var state=initial
        private set
    private fun write(s:RecoveryIntent):Boolean {
        if(s==state)return true
        if(runCatching{save(s)}.getOrDefault(false)){
            state=s
            return true
        }
        state=RecoveryIntent()
        invalidate()
        return false
    }
    @Synchronized fun enable(on:Boolean,running:Boolean)=write(RecoveryIntent(on,on&&running))
    @Synchronized fun started()=write(state.afterStart())
    @Synchronized fun stop()=write(state.stopped())
    fun restore(now:Long,vacant:()->Boolean,prepare:()->Boolean):Boolean {
        val next=synchronized(this){
            val attempt=state.claim(now)?:run{stop();return false}
            if(!write(attempt))return false
            attempt
        }
        // Binder may call onRevoke while preparing. Never hold our lock
        // across system calls, or revive an intent superseded by a stop.
        val authorized=runCatching{vacant() && state===next && prepare()}.getOrDefault(false)
        synchronized(this){
            if(state!==next)return false
            if(!authorized)stop()
            return authorized
        }
    }
    companion object {
        const val START="dev.roxi.START"
        const val RESTORE="dev.roxi.RESTORE"
        const val POLICY="dev.roxi.RECOVERY_POLICY"
    }
}

class RecoveryReceiver:BroadcastReceiver(){
    override fun onReceive(context:Context,intent:Intent){
        if(intent.action!=Intent.ACTION_BOOT_COMPLETED && intent.action!=Intent.ACTION_MY_PACKAGE_REPLACED)return
        val app=context.applicationContext as Roxi
        if(!app.recovery.state.wanted || app.state.value.status!=Status.STOPPED)return
        // The service owns the sole authorization check, also on sticky restart.
        if(app.recovery.state.claim(System.currentTimeMillis())==null ||
            !runCatching{app.onlyPhysicalNetworks()}.getOrDefault(false)){
            app.recovery.stop()
            app.record(Event.RESTORE_FAILED)
            return
        }
        runCatching{app.startForegroundService(Intent(app,Tunnel::class.java).setAction(Recovery.RESTORE))}
            .onFailure {app.recovery.stop();app.record(Event.RESTORE_FAILED)}
    }
}
