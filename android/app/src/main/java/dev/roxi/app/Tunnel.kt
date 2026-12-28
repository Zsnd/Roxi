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
import android.os.Build
import android.os.Handler
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.provider.Settings
import android.system.Os
import android.system.OsConstants
import android.system.StructTimeval
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.DatagramSocket

data class Uplink(val network:Network?,val dns:List<String>,val scope:String,val epoch:String="offline",
                  val directIpv4Only:Boolean=false,val path:String=scope)

internal enum class LinkChange { NONE, DNS, NETWORK }
internal fun Uplink.changeTo(next:Uplink):LinkChange=when {
    this==next->LinkChange.NONE
    network==next.network && epoch==next.epoch && path==next.path && directIpv4Only==next.directIpv4Only &&
        dns!=next.dns->LinkChange.DNS
    else->LinkChange.NETWORK
}

internal fun ipv4Evidence(hasV4:Boolean,v6Route:Boolean,v6Source:Boolean,confirmed:Boolean,
                          probe:(Boolean)->Boolean?):Boolean {
    if(!hasV4 || (v6Route && v6Source))return false
    if(confirmed && !v6Route && !v6Source)return true
    // With conflicting link data, only narrow direct traffic if both checks agree.
    return probe(false)==true && probe(true)==false
}

// UDP connect only performs a local route lookup. No application packet is sent.
private fun VpnService.routeAvailable(six:Boolean):Boolean?=runCatching {
    DatagramSocket(null).use { socket->
        if(!protect(socket))return null
        val ip=InetAddress.getByName(if(six)"2606:4700:4700::1111" else "1.1.1.1")
        try {
            socket.connect(InetSocketAddress(ip,53))
            val local=socket.localAddress
            !local.isAnyLocalAddress && !local.isLoopbackAddress && !local.isLinkLocalAddress &&
                (if(six)local is Inet6Address else local is Inet4Address)
        }catch(e:java.net.SocketException){
            val errno=(e.cause as? android.system.ErrnoException)?.errno
            if(errno==OsConstants.ENETUNREACH || errno==OsConstants.EAFNOSUPPORT ||
                errno==OsConstants.EADDRNOTAVAIL)false else null
        }
    }
}.getOrNull()

// Use the routes and preferred source addresses of a single physical network.
// Missing information must not suppress IPv6 on an IPv6-only or changing link.
internal fun directIpv4Only(defaults:List<InetAddress>,sources:List<InetAddress>):Boolean {
    if(defaults.none{it is Inet4Address} || sources.none{
        it is Inet4Address && !it.isAnyLocalAddress && !it.isLoopbackAddress &&
            !it.isLinkLocalAddress && !it.isMulticastAddress
    })return false
    val globalV6=sources.any{it is Inet6Address && (it.address[0].toInt() and 0xe0)==0x20}
    return !globalV6 || defaults.none{it is Inet6Address}
}

private fun android.net.LinkAddress.preferred():Boolean {
    val f=flags
    return scope==OsConstants.RT_SCOPE_UNIVERSE &&
        (f and (OsConstants.IFA_F_DADFAILED or OsConstants.IFA_F_DEPRECATED))==0 &&
        ((f and OsConstants.IFA_F_TENTATIVE)==0 || (f and OsConstants.IFA_F_OPTIMISTIC)!=0)
}

// An Android Network handle remains stable across application restarts
// but may repeat after reboot. Fail closed if the boot counter is unreadable.
private val processEpoch by lazy {java.util.UUID.randomUUID().toString()}
internal fun networkEpoch(handle:Long,boot:Int?):String {
    val generation=boot?.takeIf {it>=0}?.toString()?:processEpoch
    return "$generation:$handle"
}

// A score alone cannot tell which interface Android will use for a
// protected socket when the VPN hides the physical default network.
internal fun <T:Any> confirmedUplink(count:Int,selected:T,active:T?,preferred:T?)=
    count==1 || selected==active || selected==preferred

@Suppress("DEPRECATION")
fun Context.uplink(preferred:Network?=null,service:VpnService?=null):Uplink {
    val cm=getSystemService(ConnectivityManager::class.java)
    val active=cm.activeNetwork
    val candidates=cm.allNetworks.mapNotNull {net->
        val c=cm.getNetworkCapabilities(net)?:return@mapNotNull null
        if(!c.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN) ||
            !c.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET))return@mapNotNull null
        val score=(if(net==active)16 else 0)+
            (if(net==preferred)8 else 0)+
            (if(c.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED))4 else 0)+
            (if(c.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET))2 else 0)+
            (if(c.hasTransport(NetworkCapabilities.TRANSPORT_WIFI))1 else 0)
        net to score
    }
    val n=candidates.maxByOrNull{it.second}?.first?:return Uplink(null,emptyList(),"offline")
    val link=cm.getLinkProperties(n)
    val dns=link?.dnsServers.orEmpty().mapNotNull{it.hostAddress}
    val defaults=link?.routes.orEmpty().filter{it.isDefaultRoute}
    val gateway=defaults.mapNotNull{it.gateway?.hostAddress}.sorted()
    val routes=defaults.map{it.destination.address}
    val sources=link?.linkAddresses.orEmpty().filter{it.preferred()}.map{it.address}
    val ipv4Only=ipv4Evidence(directIpv4Only(routes,sources),routes.any{it is Inet6Address},
        sources.any{it is Inet6Address && (it.address[0].toInt() and 0xe0)==0x20},
        confirmedUplink(candidates.size,n,active,preferred)){six->service?.routeAvailable(six)}
    val prefixes=link?.linkAddresses.orEmpty().map{
        val bits=it.prefixLength
        val prefix=it.address.address.mapIndexed{i,b->
            b.toInt() and (255 shl (8-(bits-i*8).coerceIn(0,8)))
        }
        prefix.joinToString(".")+"/"+bits
    }.distinct().sorted()
    val boot=runCatching {Settings.Global.getInt(contentResolver,Settings.Global.BOOT_COUNT)}.getOrNull()
    val path=listOf(link?.interfaceName,gateway,prefixes).joinToString("|")
    return Uplink(n,dns,"$path|$dns",networkEpoch(n.networkHandle,boot),ipv4Only,path)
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
    @Volatile private var bestPhysical:Network?=null
    internal fun physicalUplink()=app.uplink(bestPhysical,this)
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
        val device=tun?:Builder().setSession("Roxi").setConfigureIntent(launch).setMtu(Policy.TUN_MTU).setMetered(false)
            .addAddress("198.18.0.1",30).addAddress("fdfe:dcba:9876::1",126)
            .addRoute("0.0.0.0",0).addRoute("::",0)
            .addDnsServer("198.18.0.2").addDnsServer("fdfe:dcba:9876::2")
            .setBlocking(false).establish()?.also{tun=it}?:throw UserError("请允许 VPN 连接")
        setUnderlyingNetworks(net?.let{arrayOf(it)})
        return ParcelFileDescriptor.dup(device.fileDescriptor).detachFd()
    }

    override fun onStartCommand(intent:Intent?,flags:Int,startId:Int):Int {
        if(intent?.action=="dev.roxi.STOP"){end(manual=true);return START_NOT_STICKY}
        val sticky=if(app.recovery.state.enabled)START_STICKY else START_NOT_STICKY
        if(ending)return START_NOT_STICKY
        if(callback!=null)return sticky
        val restoring=intent==null || intent.action==Recovery.RESTORE
        if(restoring){
            if(!app.recovery.restore(System.currentTimeMillis(),{onlyPhysicalNetworks()},{prepare(this)==null})){
                app.record(Event.RESTORE_FAILED)
                stopSelf()
                return START_NOT_STICKY
            }
        }else if(intent?.action!=Recovery.START){
            stopSelf()
            return START_NOT_STICKY
        }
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
            // activeNetwork can be the VPN itself. Ask Android which non-VPN
            // network it prefers when both Wi-Fi and cellular are connected.
            callback=object:ConnectivityManager.NetworkCallback(){
                override fun onAvailable(network:Network){
                    if(Build.VERSION.SDK_INT>=31)bestPhysical=network
                    app.networkChanged(this@Tunnel)
                }
                override fun onLost(network:Network){
                    if(bestPhysical==network)bestPhysical=null
                    app.networkChanged(this@Tunnel)
                }
                override fun onLinkPropertiesChanged(network:Network,link:android.net.LinkProperties){app.networkChanged(this@Tunnel)}
                override fun onCapabilitiesChanged(network:Network,c:NetworkCapabilities){app.networkChanged(this@Tunnel)}
            }.also{
                if(Build.VERSION.SDK_INT>=31)cm.registerBestMatchingNetworkCallback(request,it,Handler(mainLooper))
                else cm.registerNetworkCallback(request,it)
            }
            app.connect(this,restoring)
        }catch(_:Exception){app.recovery.stop();app.error("无法启动 VPN 服务");end();return START_NOT_STICKY}
        return sticky
    }

    @Synchronized private fun end(manual:Boolean=false){
        val alreadyEnding=ending
        ending=true
        if(manual)app.recovery.stop()
        if(alreadyEnding)return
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
    override fun onRevoke(){end(manual=true)}
    override fun onDestroy(){end();super.onDestroy()}
}
