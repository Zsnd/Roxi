package dev.roxi.app

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test

class DispatchTest {
    private fun batch()=JSONObject("""{"publish":{"generation":1},"probe":{"host":"test.example"}}""")

    @Test fun failedPublicationRetainsProbeAndWrite(){
        var attempts=0
        val sent=mutableListOf<String>()
        val queue=AdaptiveDispatch(
            { if(++attempts==1) throw java.io.IOException(); sent.add("routes") },
            { sent.add(JSONObject(it).getString("host")) },
            { sent.add(it) }
        )
        assertTrue(runCatching{queue.accept(batch(),"value")}.isFailure)
        assertTrue(sent.isEmpty())
        queue.flush()
        queue.flush()
        assertEquals(listOf("routes","test.example","value"),sent)
    }

    @Test fun storageFailureDoesNotBlockOrDuplicateProbe(){
        var publications=0
        var probes=0
        var writes=0
        val queue=AdaptiveDispatch({publications++},{probes++},{if(++writes==1)error("disk full")})
        queue.accept(batch(),"value")
        assertEquals(1,probes)
        queue.flush()
        assertEquals(2,writes)
        assertEquals(1,publications)
        assertEquals(1,probes)
    }

    @Test fun schedulingFailureRetriesOnlyUnsentWork(){
        var count=0
        var tried=0
        var stored=0
        val queue=AdaptiveDispatch({count++},{if(++tried==1)error("busy")},{stored++})
        assertTrue(runCatching{queue.accept(batch(),"value")}.isFailure)
        queue.flush()
        assertEquals(1,count)
        assertEquals(2,tried)
        assertEquals(1,stored)
    }
}
