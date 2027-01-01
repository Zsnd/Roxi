package dev.roxi.app

// All decisions are serialized with profile changes. Only the bounded
// authentication request runs on the I/O executor.
internal class Failover {
    private var retryAt:Long?=null
    private var pending:List<Node> = emptyList()
    private var serial=0L
    var active:Long?=null
        private set

    fun due(now:Long)=retryAt?.let{now>=it}==true

    fun cancel():Long? {
        retryAt=null
        pending=emptyList()
        return active.also{active=null}
    }

    fun observe(profile:Profile,usable:Boolean?,allowed:Boolean,now:Long,cancelProbe:(Long)->Unit):Boolean {
        if(!allowed || !profile.autoSwitch || profile.mode==Mode.DIRECT ||
            profile.backups.isEmpty() || usable!=false){
            cancel()?.let(cancelProbe)
            return false
        }
        if(active!=null)return false
        if(retryAt==null){
            retryAt=now+5_000
            return false
        }
        retryAt=null
        pending=profile.backups
        return true
    }

    fun next():Pair<Long,Node>? {
        if(active!=null)return null
        val node=pending.firstOrNull()?:return null
        pending=pending.drop(1)
        val id=++serial
        active=id
        return id to node
    }

    fun complete(id:Long,passed:Boolean):Boolean {
        if(active!=id)return false
        active=null
        if(passed)pending=emptyList()
        return true
    }
}
