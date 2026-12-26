package dev.roxi.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.VpnService
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.provider.Settings
import android.system.Os
import android.system.OsConstants
import android.system.StructTimeval
import java.net.Inet6Address
import java.net.InetSocketAddress

data class Uplink(val network:Network?,val dns:List<String>,val scope:String,val epoch:String="offline")

// An Android Network handle remains stable across application restarts
// but may repeat after reboot. Fail closed if the boot counter is unreadable.
private val processEpoch by lazy {java.util.UUID.randomUUID().toString()}
internal fun networkEpoch(handle:Long,boot:Int?):String {
    val generation=boot?.takeIf {it>=0}?.toString()?:processEpoch
    return "$generation:$handle"
}
@Suppress("DEPRECATION")
fun Context.uplink():Uplink {
    val cm=getSystemService(ConnectivityManager::class.java)
    val n=cm.allNetworks.mapNotNull {net->
        val c=cm.getNetworkCapabilities(net)?:return@mapNotNull null
        if(!c.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN) ||
            !c.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET))return@mapNotNull null
        val score=(if(net==cm.activeNetwork)8 else 0)+
            (if(c.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED))4 else 0)+
            (if(c.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET))2 else 0)+
            (if(c.hasTransport(NetworkCapabilities.TRANSPORT_WIFI))1 else 0)
        net to score
    }.maxByOrNull{it.second}?.first?:return Uplink(null,emptyList(),"offline")
    val link=cm.getLinkProperties(n)
    val dns=link?.dnsServers.orEmpty().mapNotNull{it.hostAddress}
    val gateway=link?.routes.orEmpty().filter{it.isDefaultRoute}.mapNotNull{it.gateway?.hostAddress}.sorted()
    val prefixes=link?.linkAddresses.orEmpty().map{
        val bits=it.prefixLength
        val prefix=it.address.address.mapIndexed{i,b->
            b.toInt() and (255 shl (8-(bits-i*8).coerceIn(0,8)))
        }
        prefix.joinToString(".")+"/"+bits
    }.distinct().sorted()
    val boot=runCatching {Settings.Global.getInt(contentResolver,Settings.Global.BOOT_COUNT)}.getOrNull()
    return Uplink(n,dns,listOf(link?.interfaceName,gateway,prefixes,dns).joinToString("|"),
        networkEpoch(n.networkHandle,boot))
}

// Android permits datagram ping sockets without root. Explicitly bind to the
// physical uplink, so the ICMP measurement never times a trip inside the tunnel.
fun nodePing(link:Uplink,node:Node):String {
    val physical=link.network?:error("offline")
    val all=physical.getAllByName(node.host)
    val ip=all.firstOrNull{it !is Inet6Address}?:all.first()
    val six=ip is Inet6Address
    val socket=Os.socket(if(six)OsConstants.AF_INET6 else OsConstants.AF_INET,OsConstants.SOCK_DGRAM,
        if(six)OsConstants.IPPROTO_ICMPV6 else OsConstants.IPPROTO_ICMP)
    try {
        physical.bindSocket(socket)
        Os.setsockoptTimeval(socket,OsConstants.SOL_SOCKET,OsConstants.SO_RCVTIMEO,StructTimeval.fromMillis(2200))
        val data=ByteArray(16)
        data[0]=if(six)128.toByte() else 8
        data[7]=1
        val start=SystemClock.elapsedRealtimeNanos()
        Os.sendto(socket,data,0,data.size,0,ip,0)
        val answer=ByteArray(96)
        val from=InetSocketAddress(0)
        val size=Os.recvfrom(socket,answer,0,answer.size,0,from)
        val ms=(SystemClock.elapsedRealtimeNanos()-start+500000)/1000000
        check(size>=8 && from.address==ip && answer[0]==(if(six)129.toByte() else 0.toByte()) && answer[7]==1.toByte())
        return ms.coerceAtLeast(1).toString()+" ms"
    }finally{Os.close(socket)}
}

class Tunnel:VpnService(){
    private val app get()=application as Roxi
    private val cm by lazy { getSystemService(ConnectivityManager::class.java) }
    private var callback:ConnectivityManager.NetworkCallback?=null
    private var tun:ParcelFileDescriptor?=null
    private val flags=PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
    private val launch by lazy {PendingIntent.getActivity(this,0,Intent(this,MainActivity::class.java),flags)}
    @Volatile var ending=false
        private set

    fun owner(proto:Int,src:String,sport:Int,dst:String,dport:Int):String {
        val uid=cm.getConnectionOwnerUid(proto,InetSocketAddress(src,sport),InetSocketAddress(dst,dport))
        if(uid<0)return ""
        return packageManager.getPackagesForUid(uid)?.firstOrNull().orEmpty()
    }

    fun attach(net:Network?):Int {
        check(!ending)
        val device=tun?:Builder().setSession("Roxi").setConfigureIntent(launch).setMtu(1500)
            .addAddress("198.18.0.1",30).addAddress("fdfe:dcba:9876::1",126)
            .addRoute("0.0.0.0",0).addRoute("::",0)
            .addDnsServer("198.18.0.2").addDnsServer("fdfe:dcba:9876::2")
            .setBlocking(false).establish()?.also{tun=it}?:throw UserError("请允许 VPN 连接")
        setUnderlyingNetworks(net?.let{arrayOf(it)})
        return ParcelFileDescriptor.dup(device.fileDescriptor).detachFd()
    }

    override fun onStartCommand(intent:Intent?,flags:Int,startId:Int):Int {
        if(intent?.action=="dev.roxi.STOP"){end();return START_NOT_STICKY}
        if(callback!=null || ending)return START_NOT_STICKY
        try{
            val manager=getSystemService(NotificationManager::class.java)
            manager.createNotificationChannel(NotificationChannel("tunnel","VPN",NotificationManager.IMPORTANCE_LOW))
            val stop=PendingIntent.getService(this,1,Intent(this,Tunnel::class.java).setAction("dev.roxi.STOP"),this.flags)
            val notification=Notification.Builder(this,"tunnel").setContentTitle("Roxi").setContentText("VPN 已开启")
                .setContentIntent(launch).setSmallIcon(R.drawable.ic_status).setOngoing(true)
                .addAction(Notification.Action.Builder(null,"停止",stop).build()).build()
            startForeground(505,notification)
            val request=NetworkRequest.Builder().addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                .addCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN).build()
            callback=object:ConnectivityManager.NetworkCallback(){
                override fun onAvailable(network:Network){app.networkChanged(this@Tunnel)}
                override fun onLost(network:Network){app.networkChanged(this@Tunnel)}
                override fun onLinkPropertiesChanged(network:Network,link:android.net.LinkProperties){app.networkChanged(this@Tunnel)}
                override fun onCapabilitiesChanged(network:Network,c:NetworkCapabilities){app.networkChanged(this@Tunnel)}
            }.also{cm.registerNetworkCallback(request,it)}
            app.connect(this)
        }catch(_:Exception){app.error("无法启动 VPN 服务");end()}
        return START_NOT_STICKY
    }

    @Synchronized private fun end(){
        if(ending)return
        ending=true
        app.disconnect(this)
    }
    fun finish(){
        ending=true
        callback?.let{runCatching{cm.unregisterNetworkCallback(it)}}
        callback=null
        runCatching{tun?.close()}
        tun=null
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }
    override fun onRevoke()=end()
    override fun onDestroy(){end();super.onDestroy()}
}
