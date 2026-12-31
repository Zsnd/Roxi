package dev.roxi.app

import java.util.concurrent.ExecutorService
import java.util.concurrent.Future
import java.util.concurrent.atomic.AtomicLong
import org.json.JSONArray
import org.json.JSONObject
import org.json.JSONTokener

// Android owns the encrypted archive and asynchronous transport. The engine
// makes all routing decisions against its own live observations.
class AdaptiveSession internal constructor(
    scopeId:String,networkEpoch:String,
    private val pool:ExecutorService,
    private val load:(String)->String?,
    private val store:(String,String)->Unit,
    private val call:(String,String,String,Int)->String,
    private val step:(ByteArray)->ByteArray?
){
    constructor(api:LocalApi,pool:ExecutorService,vault:Vault,scopeId:String,networkEpoch:String):
        this(scopeId,networkEpoch,pool,vault::read,vault::write,api::call,Native::adaptiveStep)

    private companion object {
        // Odd generations open a session. Reserve the immediately following
        // even generation for its drain, including across hot reloads.
        val next=AtomicLong(1)
        const val base="proxies/HY2/route-"
    }

    private val generation=next.getAndAdd(2)
    private val scope=digest("$scopeId|$networkEpoch")
    private val key="network-"+digest(scopeId)
    private var active=false
    private var checkpoint=JSONArray()
    private var awaitingPublication:JSONArray?=null
    private var probe:Future<String>?=null
    private class Frame(val data:ByteArray,val completed:Boolean)
    private var pending:Frame?=null
    private var sequence=1L
    private val dispatch=AdaptiveDispatch(
        publish={
            call(base+"choices","PUT",it,1900)
            awaitingPublication?.let { rows->checkpoint=rows }
            awaitingPublication=null
        },
        schedule={request->
            check(probe==null)
            probe=pool.submit<String>{call(base+"test","POST",request,7000)}
        },
        save={store(key,it)}
    )

    private fun input(views:Boolean,number:Long)=JSONObject().put("generation",generation)
        .put("sequence",number).put("changesOnly",true).put("views",views)

    fun begin():List<String> {
        check(!active)
        active=true
        val rows=runCatching{restore(load(key).orEmpty())}.getOrElse{JSONArray()}
        val request=input(false,0).put("begin",true).put("remembered",rows)
        val msg=invoke(request.toString().encodeToByteArray())
        check(msg.has("publish"))
        awaitingPublication=msg.getJSONArray("memory")
        dispatch.accept(msg)
        return emptyList()
    }

    private fun frame(showRows:Boolean):Frame {
        val finished=probe?.takeIf{it.isDone}
        val data=input(showRows,sequence)
        if(finished!=null){
            // A completed Future cannot later supply a matching reply. Drop
            // stale evidence and release the probe slot as a transport failure.
            val pair=runCatching{readPair(finished.get())}.getOrNull()
            if(pair==null)data.put("failed",true) else data.put("result",pair)
        }
        return Frame(data.toString().encodeToByteArray(),finished!=null)
    }

    fun tick(showRows:Boolean):List<String> {
        check(active)
        dispatch.flush()
        // The engine can advance before JNI returns the reply. Retry the
        // identical request, even if a probe finished or the UI changed.
        val request=pending?:frame(showRows).also{pending=it}
        val msg=invoke(request.data)
        // An omitted memory field means unchanged. An empty array revokes all.
        val saved=if(msg.has("memory")){
            val rows=msg.getJSONArray("memory")
            if(msg.has("publish"))awaitingPublication=rows else checkpoint=rows
            encode(rows)
        }else null
        if(request.completed)probe=null
        pending=null
        sequence++
        // Dispatch queues unsent actions itself. Do not replay a consumed step.
        dispatch.accept(msg,saved)
        val views=msg.optJSONArray("views")?:return emptyList()
        return List(minOf(views.length(),100)){ i->
            val v=views.getJSONObject(i)
            val label=when{
                v.optBoolean("cooling")->"已回退"
                v.optBoolean("rechecking")->"复测中"
                v.optString("mode")=="direct"->"直连"
                v.optString("mode")=="trial"->"试用直连"
                else->"观察中"
            }
            val times=if(v.optInt("directMs")>0 && v.optInt("proxyMs")>0)
                " · " + v.getInt("directMs") + " / " + v.getInt("proxyMs") + " ms" else ""
            v.getJSONObject("target").getString("host")+"  ·  "+label+times
        }
    }

    // JSONObject(String) alone accepts garbage after the first JSON value.
    private fun readObject(raw:String):JSONObject {
        val text=raw.trim(' ','\r','\n','\t')
        require(text.startsWith('{'))
        val tokens=JSONTokener(text)
        val value=JSONObject(tokens)
        require(!tokens.more())
        return value
    }

    private fun invoke(input:ByteArray):JSONObject {
        val msg=readObject(checkNotNull(step(input)).decodeToString(throwOnInvalidSequence=true))
        check(!msg.has("error") && msg.integer("generation")==generation)
        if(msg.has("publish"))check(msg.getJSONObject("publish").integer("generation")==generation)
        if(msg.has("probe"))check(msg.getJSONObject("probe").integer("generation")==generation)
        return msg
    }

    private fun readPair(raw:String):JSONObject {
        val pair=readObject(raw)
        require(pair.integer("generation")==generation)
        for(name in listOf("direct","hy2")){
            val row=pair.getJSONObject(name)
            require(row.get("status") as String in setOf("ok","timeout","reset","changed","passive","unknown"))
            if(row.has("elapsedMs"))require(row.integer("elapsedMs") in 0L..0xffffffffL)
        }
        return pair
    }

    private fun JSONObject.integer(name:String):Long=when(val value=get(name)){
        is Int->value.toLong()
        is Long->value
        else->error("Invalid integer")
    }

    private fun JSONObject.target()=(get("host") as String) to (get("process") as String)

    private fun JSONArray.containsGrant(row:JSONObject):Boolean {
        for(i in 0 until length()){
            val other=getJSONObject(i)
            if(other.target()==row.target() && other.getString("pin")==row.getString("pin") &&
                other.getString("family")==row.getString("family") &&
                other.integer("expiresMs")==row.integer("expiresMs"))return true
        }
        return false
    }

    private fun restore(raw:String):JSONArray {
        if(raw.isEmpty())return JSONArray()
        require(raw.length<=256*1024 && raw.encodeToByteArray().size<=256*1024)
        val archive=readObject(raw)
        require(archive.integer("format")==1L && archive.get("scope")==scope)
        val rows=archive.getJSONArray("rows")
        for(i in 0 until rows.length()){
            val row=rows.getJSONObject(i)
            row.target()
            require(row.get("family") is String && row.get("pin") is String)
            // Do not let a missing legacy expiry decode as a permanent grant.
            row.integer("expiresMs")
        }
        return rows
    }

    private fun encode(rows:JSONArray)=if(rows.length()==0)"" else
        JSONObject().put("format",1).put("scope",scope).put("rows",rows).toString()

    fun close(){
        if(!active)return
        active=false
        probe?.cancel(true)
        // A missing or invalid receipt could hide a withdrawal since the
        // last step. In that case no direct grant may survive a restart.
        val saved=runCatching{
            val msg=JSONObject().put("generation",generation+1).put("choices",JSONArray()).put("drain",true)
            val receipt=readObject(call(base+"choices","PUT",msg.toString(),1900))
            check(pending==null && receipt.integer("generation")==generation)
            val rows=receipt.getJSONArray("revoked")
            val revoked=HashSet<Pair<String,String>>()
            for(i in 0 until rows.length())revoked.add(rows.getJSONObject(i).target())
            val retained=JSONArray()
            for(i in 0 until checkpoint.length()){
                val row=checkpoint.getJSONObject(i)
                // A lost PUT reply cannot authorize additions or undo removals.
                if(row.target() !in revoked && awaitingPublication?.containsGrant(row)!=false)retained.put(row)
            }
            encode(retained)
        }.getOrDefault("")
        store(key,saved)
    }
}
