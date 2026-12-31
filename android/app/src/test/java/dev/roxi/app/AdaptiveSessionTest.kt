package dev.roxi.app

import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.*
import org.junit.Test

class AdaptiveSessionTest {
    private val pool=Executors.newSingleThreadExecutor()
    private val scope=digest("node|wifi")
    private val key="network-"+digest("node")
    private val seed=JSONObject("""{"host":"cdn.example.com","process":"org.example","pin":"8.8.8.8","family":"v4","expiresMs":0}""")
    private fun archive(rows:JSONArray)=JSONObject().put("scope",scope).put("format",1).put("rows",rows).toString()
    private var saved=archive(JSONArray().put(seed))
    private val writes=mutableListOf<String>()
    private val frames=mutableListOf<JSONObject>()
    private val choices=mutableListOf<JSONObject>()
    private var gen=0L
    private fun reply()=JSONObject().put("generation",gen)
    private var receipt:()->String={reply().put("revoked",JSONArray()).toString()}
    private var probe:()->String={error("unexpected probe")}
    private var advance:()->JSONObject={reply()}
    private var loseReply=false
    private var failPublish=false

    private fun session(epoch:String="wifi")=AdaptiveSession("node",epoch,pool,
        {assertEquals(key,it);saved},
        {k,v->assertEquals(key,k);saved=v;writes.add(v)},
        {path,method,body,timeout->
            if(path.endsWith("choices")){
                assertEquals("PUT",method)
                val msg=JSONObject(body)
                choices.add(msg)
                if(failPublish && !msg.optBoolean("drain"))throw java.io.IOException()
                if(msg.optBoolean("drain"))receipt() else ""
            }else{
                require(path.endsWith("test") && method=="POST" && timeout==7000)
                probe()
            }
        },
        {bytes->
            val frame=JSONObject(bytes.decodeToString())
            frames.add(frame)
            assertTrue(frame.getBoolean("changesOnly"))
            val response=if(frame.optBoolean("begin")){
                assertEquals(0L,frame.getLong("sequence"))
                gen=frame.getLong("generation")
                val rows=frame.getJSONArray("remembered")
                val publication=reply().put("automatic",true).put("choices",JSONArray()).put("remembered",rows)
                reply().put("memory",rows).put("publish",publication)
            }else advance()
            if(loseReply)null else response.toString().encodeToByteArray()
        })

    @After fun stop(){pool.shutdownNow()}

    @Test fun restoreAndDrainKeepTheSameNetworkAndRemoveOnlyRevokedTargets(){
        saved=archive(JSONArray().put(seed).put(JSONObject(seed.toString()).put("process","org.other")))
        val first=session()
        first.begin()
        val original=gen
        assertEquals(2,choices.single().getJSONArray("remembered").length())
        receipt={reply().put("revoked",JSONArray().put(seed)).toString()}
        first.close()
        assertEquals(original+1,choices.last().getLong("generation"))
        val archive=JSONObject(saved)
        assertEquals(1,archive.getInt("format"))
        assertEquals(scope,archive.getString("scope"))
        assertEquals(1,archive.getJSONArray("rows").length())
        assertEquals("org.other",archive.getJSONArray("rows").getJSONObject(0).getString("process"))
        val next=session("mobile")
        next.begin()
        assertEquals(original+2,gen)
        assertEquals(0,choices.last().getJSONArray("remembered").length())
        next.close()
        first.close()
        assertEquals(4,choices.size)
        assertThrows(IllegalStateException::class.java){first.tick(false)}
    }

    @Test fun invalidArchiveAndUnacknowledgedDrainsDoNotReplayGrants(){
        for(bad in listOf("broken",saved+"garbage",saved+" {}",JSONObject(saved).put("format",2).toString(),
            archive(JSONArray().put(JSONObject(seed.toString()).apply{remove("expiresMs")})),
            " ".repeat(256*1024)+saved)){
            saved=bad
            val current=session()
            current.begin()
            assertEquals(0,choices.last().getJSONArray("remembered").length())
            current.close()
        }
        for(bad in listOf("","{}", """{"generation":0,"revoked":[]}""","malformed")){
            saved=archive(JSONArray().put(seed))
            val current=session()
            current.begin()
            assertEquals(1,choices.last().getJSONArray("remembered").length())
            receipt={bad}
            current.close()
            assertEquals("",saved)
        }
    }

    @Test fun receiptMustConsumeTheEntireResponse(){
        for(suffix in listOf("garbage"," {}","\n/*comment*/","\r\n\t ")){
            saved=archive(JSONArray().put(seed))
            val current=session()
            current.begin()
            receipt={reply().put("revoked",JSONArray()).toString()+suffix}
            current.close()
            assertEquals(suffix.isBlank(),saved.isNotEmpty())
        }
    }

    @Test fun hiddenTicksSendOnlyFlagsAndPersistRevocationsOnce(){
        val current=session()
        current.begin()
        repeat(3){assertTrue(current.tick(false).isEmpty())}
        for((index,frame) in frames.drop(1).withIndex()){
            assertEquals(setOf("generation","sequence","changesOnly","views"),frame.keys().asSequence().toSet())
            assertEquals(index+1,frame.getInt("sequence"))
            assertFalse(frame.getBoolean("views"))
        }
        assertTrue(writes.isEmpty())
        advance={reply().put("memory",JSONArray())}
        current.tick(false)
        advance={reply().put("views",JSONArray("""[{"target":{"host":"cdn.example.com","process":"org.example"},
            "mode":"trial","directMs":20,"proxyMs":300}]"""))}
        assertEquals("cdn.example.com  ·  试用直连 · 20 / 300 ms",current.tick(true).single())
        assertTrue(frames.last().getBoolean("views"))
        assertEquals(listOf(""),writes)
        current.close()
        assertEquals("",saved)
    }

    @Test fun pendingProbeDeliversItsPairOnlyOnceAndRetriesAfterRejectedFrame(){
        val current=session()
        val release=CountDownLatch(1)
        current.begin()
        probe={
            release.await()
            reply().put("direct",JSONObject("""{"status":"ok","elapsedMs":15}"""))
                .put("hy2",JSONObject("""{"status":"ok","elapsedMs":100}""")).toString()
        }
        advance={reply().put("probe",reply().put("connectionId","one").put("host","cdn.example.com"))}
        current.tick(false)
        advance={reply()}
        current.tick(false)
        assertFalse(frames.last().has("result") || frames.last().has("failed"))
        release.countDown()
        pool.submit{}.get(2,TimeUnit.SECONDS)
        advance={reply().put("generation",gen+1)}
        assertThrows(IllegalStateException::class.java){current.tick(false)}
        advance={reply()}
        current.tick(false)
        assertEquals(15,frames.last().getJSONObject("result").getJSONObject("direct").getInt("elapsedMs"))
        current.tick(false)
        assertFalse(frames.last().has("result"))
        current.close()
    }

    @Test fun missingReplyReplaysTheSameStepAndDeliversItsActionsOnce(){
        val current=session()
        current.begin()
        val release=CountDownLatch(1)
        probe={
            release.await()
            reply().put("direct",JSONObject("""{"status":"ok","elapsedMs":15}"""))
                .put("hy2",JSONObject("""{"status":"ok","elapsedMs":100}""")).toString()
        }
        advance={reply().put("probe",reply().put("connectionId","one").put("host","cdn.example.com"))}
        current.tick(false)
        val cached=reply().put("memory",JSONArray())
            .put("publish",reply().put("automatic",true).put("choices",JSONArray()))
        advance={cached}
        loseReply=true
        assertThrows(IllegalStateException::class.java){current.tick(false)}
        val lost=frames.last()
        assertEquals(2L,lost.getLong("sequence"))
        assertTrue(writes.isEmpty())
        release.countDown()
        pool.submit{}.get(2,TimeUnit.SECONDS)
        loseReply=false
        current.tick(true)
        assertEquals(lost.toString(),frames.last().toString())
        assertEquals(listOf(""),writes)
        assertEquals(2,choices.size)
        advance={reply()}
        current.tick(true)
        assertTrue(frames.last().getBoolean("views"))
        assertEquals(3L,frames.last().getLong("sequence"))
        assertEquals(gen,frames.last().getJSONObject("result").getLong("generation"))
        assertEquals(2,choices.size)
        current.close()
    }

    @Test fun lostPublicationCannotPersistNewGrantsOrRestoreWithdrawals(){
        val removed=JSONObject(seed.toString()).put("host","old.example.com")
        val moved=JSONObject(seed.toString()).put("host","moved.example.com")
        saved=archive(JSONArray().put(seed).put(removed).put(moved))
        val current=session()
        current.begin()
        val proposed=JSONArray().put(seed).put(JSONObject(moved.toString()).put("pin","8.8.4.4"))
            .put(JSONObject(seed.toString()).put("host","new.example.com"))
        advance={reply().put("memory",proposed).put("publish",reply())}
        failPublish=true
        assertThrows(java.io.IOException::class.java){current.tick(false)}
        assertTrue(writes.isEmpty())
        current.close()
        val rows=JSONObject(saved).getJSONArray("rows")
        assertEquals(1,rows.length())
        assertEquals(seed.getString("host"),rows.getJSONObject(0).getString("host"))
    }

    @Test fun acknowledgedRetryCommitsTheProposedCheckpoint(){
        saved=""
        val current=session()
        current.begin()
        advance={reply().put("memory",JSONArray().put(seed)).put("publish",reply())}
        failPublish=true
        assertThrows(java.io.IOException::class.java){current.tick(false)}
        failPublish=false
        advance={reply()}
        current.tick(false)
        assertEquals(1,writes.size)
        current.close()
        assertEquals(seed.getString("host"),JSONObject(saved).getJSONArray("rows").getJSONObject(0).getString("host"))
    }

    @Test fun closingBeforeRecoveryForgetsTheUnconfirmedCheckpoint(){
        val current=session()
        current.begin()
        loseReply=true
        assertThrows(IllegalStateException::class.java){current.tick(false)}
        current.close()
        assertTrue(choices.last().getBoolean("drain"))
        assertEquals("",saved)
    }

    @Test fun staleProbeDoesNotGrantARouteOrBlockTheNextProbe(){
        val current=session()
        current.begin()
        probe={reply().put("generation",gen+2).put("direct",JSONObject("""{"status":"ok"}"""))
            .put("hy2",JSONObject("""{"status":"ok"}""")).toString()}
        advance={reply().put("probe",reply().put("connectionId","one").put("host","cdn.example.com"))}
        current.tick(false)
        pool.submit{}.get(2,TimeUnit.SECONDS)
        probe={reply().put("direct",JSONObject("""{"status":"ok"}""")).put("hy2",JSONObject("""{"status":"ok"}""")).toString()}
        advance={reply().put("probe",reply().put("connectionId","two").put("host","cdn.example.com"))}
        current.tick(false)
        assertTrue(frames.last().getBoolean("failed"))
        assertFalse(frames.last().has("result"))
        pool.submit{}.get(2,TimeUnit.SECONDS)
        advance={reply()}
        current.tick(false)
        assertEquals(gen,frames.last().getJSONObject("result").getLong("generation"))
        current.close()
    }

    @Test fun failedProbeReportsCompletionAndNeverChangesTheGeneration(){
        val current=session()
        current.begin()
        probe={throw java.io.IOException()}
        advance={reply().put("probe",reply().put("connectionId","one").put("host","cdn.example.com"))}
        current.tick(false)
        pool.submit{}.get(2,TimeUnit.SECONDS)
        advance={reply()}
        current.tick(false)
        assertTrue(frames.last().getBoolean("failed"))
        assertFalse(frames.last().has("result"))
        assertEquals(gen,frames.last().getLong("generation"))
        current.tick(false)
        assertFalse(frames.last().has("failed"))
        current.close()
    }
}
