package dev.roxi.app

import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test

class SessionSamplerTest {
    private fun full(bytes:Long)=JSONObject("""{
        "uploadTotal":$bytes,"downloadTotal":0,
        "proxyUploadTotal":$bytes,"proxyDownloadTotal":0,
        "directUploadTotal":0,"directDownloadTotal":0,
        "connections":[{"id":"a","metadata":{"host":"a.example"}},
                       {"id":"b","metadata":{"host":"b.example"}}]
    }""")

    @Test fun idleBackgroundDoesNotDrainEnumerateOrPublish(){
        val before=UiState()
        val state=MutableStateFlow(before)
        val counts=Counters()
        var reads=0L
        val session=SessionSampler(counts,state,{error("no events")},{
            longArrayOf(++reads,0,reads,0,0,0,0)
        },{error("empty queue")})
        repeat(60){session.sample(null,0,(it+1)*1000L){error("background snapshot")}}
        assertSame(before,state.value)
        assertEquals(60L,counts.total.proxy.up)
        for(panel in listOf(Cmd.Panel.BASIC,Cmd.Panel.ADAPTIVE)){
            session.sample(panel,0,(reads+1)*1000L){error("unrequested details")}
            assertEquals(reads,state.value.total.proxy.up)
            assertEquals(1L,state.value.speed.up)
        }
    }

    @Test fun hiddenCloseSurvivesFullRefreshAndKeepsOriginalEpoch(){
        val state=MutableStateFlow(UiState())
        var drains=0
        val events=mutableListOf<Event>()
        val session=SessionSampler(Counters(),state,{events.add(it)},
            {longArrayOf(15,0,15,0,0,0,1)},{
                drains++
                """[{"id":"a","metadata":{"host":"a.example"},"failure":"reset"}]""".encodeToByteArray()
            })
        session.sample(Cmd.Panel.FLOWS,1,1000){full(10)}
        val visible=state.value
        session.sample(null,2,2000){error("hidden")}
        assertSame(visible,state.value)
        assertEquals(listOf(Event.FLOW_FAILED),events)
        session.sample(Cmd.Panel.FLOWS,2,3000){
            full(20).also{it.getJSONArray("connections").remove(0)}
        }
        assertEquals(1,drains)
        assertEquals(20L,state.value.session.proxy.up)
        assertEquals(listOf("b","a"),state.value.flows.map{it.id})
        assertTrue(state.value.flows.first().active)
        assertFalse(state.value.flows.last().active)
        assertTrue(state.value.flows.all{it.epoch==1L})
        assertEquals("连接被重置",state.value.flows.last().failure)
    }

    @Test fun saturatedQueueReconcilesMissingClosesEvenWhenHidden(){
        val state=MutableStateFlow(UiState())
        val session=SessionSampler(Counters(),state,{},
            {longArrayOf(10,0,10,0,0,0,128)},{error("must reconcile in a single full drain")})
        session.sample(Cmd.Panel.FLOWS,1,1000){full(5)}
        session.sample(null,1,2000){
            full(10).put("connections",org.json.JSONArray()).put("closed",
                org.json.JSONArray("""[{"id":"c","metadata":{"host":"c.example"}}]"""))
        }
        assertTrue(state.value.flows.all{it.active})
        session.publish()
        assertTrue(state.value.flows.none{it.active})
        assertEquals("c",state.value.flows.first().id)
        assertEquals(10L,state.value.total.proxy.up)
    }

    @Test fun failedNativeReadCountsAsFailureAndDoesNotEraseDrainedRows(){
        val state=MutableStateFlow(UiState())
        val traffic=TrafficStore({null},{},{true},{})
        val monitor=SessionMonitor(traffic)
        var ok=true
        val session=SessionSampler(traffic.counts,state,{},
            {if(ok)longArrayOf(3,0,3,0,0,0,1) else null},
            {"""[{"id":"a","metadata":{"host":"a.example"}}]""".encodeToByteArray()})
        fun poll()=monitor.poll(1000){session.sample(null,1,1000){error("hidden")}}
        assertTrue(poll())
        ok=false
        repeat(4){assertTrue(poll())}
        assertFalse(poll())
        assertTrue(runCatching{session.sample(Cmd.Panel.FLOWS,1,8000){error("offline")}}.isFailure)
        session.publish()
        assertEquals("a",state.value.flows.single().id)
        assertEquals(3L,state.value.total.proxy.up)
    }
}
