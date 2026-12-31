package dev.roxi.app

import java.io.InputStream
import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.InetAddress
import java.net.Proxy
import java.net.ServerSocket
import java.net.URL
import java.security.MessageDigest
import java.util.UUID
import org.json.JSONObject

object Native {
    init { System.loadLibrary("roxi") }
    @Volatile var service:Tunnel?=null
    external fun start(config:String,home:String,fd:Int):String
    external fun stop()
    external fun pauseForReload()
    external fun resetNetwork()
    external fun suspendAdaptive()
    external fun pollStats():LongArray?
    external fun drainClosed():ByteArray?
    external fun adaptiveStep(input:ByteArray):ByteArray?
    external fun updateRules(payload:String):Boolean
    external fun updateDNS(payload:String):Boolean
    external fun validateRules(rulesDir:String):Boolean
    fun protectSocket(fd:Int):Boolean = runCatching { service?.protect(fd)==true }.getOrDefault(false)
    fun packageFor(protocol:Int,src:String,sport:Int,dst:String,dport:Int):String =
        runCatching {service?.owner(protocol,src,sport,dst,dport).orEmpty()}.getOrDefault("")
}

internal fun InputStream.limited(max:Int):ByteArray=use { input ->
    val out=ByteArrayOutputStream()
    val buf=ByteArray(16384)
    while(true){
        val n=input.read(buf)
        if(n<0)break
        require(out.size()+n<=max)
        out.write(buf,0,n)
    }
    out.toByteArray()
}

internal fun digest(s:String)=MessageDigest.getInstance("SHA-256").digest(s.toByteArray())
    .joinToString(""){(it.toInt() and 255).toString(16).padStart(2,'0')}

class LocalApi {
    val port=ServerSocket(0,1,InetAddress.getByName("127.0.0.1")).use { it.localPort }
    val token=UUID.randomUUID().toString()
    fun call(path:String,method:String="GET",body:String?=null,timeout:Int=1900):String {
        val c=URL("http://127.0.0.1:$port/$path").openConnection(Proxy.NO_PROXY) as HttpURLConnection
        try {
            c.instanceFollowRedirects=false
            c.useCaches=false
            c.connectTimeout=1200
            c.readTimeout=timeout
            c.requestMethod=method
            c.setRequestProperty("Authorization","Bearer $token")
            if(body!=null){
                c.setRequestProperty("Content-Type","application/json")
                c.doOutput=true
                c.outputStream.use {it.write(body.toByteArray())}
            }
            check(c.responseCode in 200..299)
            return String(c.inputStream.limited(16*1024*1024),Charsets.UTF_8)
        } finally {c.disconnect()}
    }

    fun exitDelay(backup:Boolean=false):String {
        val path="proxies/HY2"
        val host=if(backup)"cp.cloudflare.com" else "www.google.com"
        val result=JSONObject(call("$path/delay?url=https%3A%2F%2F$host%2Fgenerate_204&timeout=5000&expected=204",timeout=6200))
        val alive=JSONObject(call(path)).getJSONObject("extra").getJSONObject("https://$host/generate_204").getBoolean("alive")
        val value=result.getInt("delay")
        check(alive&&value in 1..65535)
        return "$value ms"
    }
}

// Finish publication and probe dispatch before asking the engine for another step.
internal class AdaptiveDispatch(
    private val publish:(String)->Unit,
    private val schedule:(String)->Unit,
    private val save:(String)->Unit
){
    private var choices:String?=null
    private var request:String?=null
    private var memory:String?=null

    fun accept(msg:JSONObject,checkpoint:String?=null){
        check(choices==null && request==null)
        choices=msg.optJSONObject("publish")?.toString()
        request=msg.optJSONObject("probe")?.toString()
        if(checkpoint!=null)memory=checkpoint
        flush()
    }
    fun flush(){
        choices?.let{publish(it);choices=null}
        request?.let{schedule(it);request=null}
        // Disk failure must not block the live route decision or lose a probe.
        memory?.let{value->runCatching{save(value)}.onSuccess{memory=null}}
    }
}
