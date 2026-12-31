package dev.roxi.app

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Test
import org.junit.Assert.*
import java.time.YearMonth

class TrafficTest {
    private fun sample(p:Long,d:Long)=JSONObject()
        .put("uploadTotal",p+d).put("downloadTotal",(p+d)*2)
        .put("proxyUploadTotal",p).put("proxyDownloadTotal",p*2)
        .put("directUploadTotal",d).put("directDownloadTotal",d*2)

    @Test fun reloadAndRestart() {
        val t=Counters()
        t.reset(100,true)
        t.observe(sample(100,200),1100)
        assertEquals(Bytes(300,600),t.speed)
        t.observe(sample(100,200),2100)
        assertEquals(Bytes(),t.speed)
        t.reset(2200,false)
        t.observe(sample(2,3),3200)
        assertEquals(Totals(Bytes(102,204),Bytes(203,406)),t.session)
        val copy=Counters(t.encode())
        assertEquals(t.session,copy.total)
        assertEquals(t.session,copy.month)
        assertEquals(Totals(),copy.session)
        copy.reset(3500,true)
        copy.observe(sample(1,2),4500)
        assertEquals(Bytes(103,206),copy.total.proxy)
        assertEquals(Bytes(2,4),copy.session.direct)
    }
    @Test fun monthUsesOnlySubsequentDeltas(){
        val t=Counters()
        t.reset(0,true)
        t.observe(sample(50,60),1000)
        t.observe(sample(55,72),2000,YearMonth.now().plusMonths(1).toString())
        assertEquals(Totals(Bytes(5,10),Bytes(12,24)),t.month)
        assertEquals(t.total,t.session)
        assertEquals(Totals(),Counters(t.encode()).month)
    }
    @Test fun activeAndRecentlyClosed(){
        val row=JSONObject("""{"connections":[{"id":"1","metadata":{"network":"udp","destinationIP":"2001:db8::1","destinationPort":443,"process":"a.b"},"chains":["DIRECT"],"rule":"RuleSet","rulePayload":"cn-ip","download":24}]}""")
        val active=recent(row,emptyList()).single()
        assertTrue(active.active)
        assertEquals("直连",active.exit)
        assertEquals("国内 IP",active.rule)
        assertEquals("[2001:db8::1]:443",active.target)
        assertEquals(24L,active.down)
        assertFalse(recent(JSONObject(),listOf(active)).single().active)
        assertEquals(1,recent(row,listOf(active)).size)
    }
    @Test fun invalidSamplesAreRejected(){
        val t=Counters()
        assertTrue(runCatching{t.observe(sample(6,12).put("uploadTotal",0),500)}.isFailure)
        assertEquals(Totals(),t.total)
    }

    @Test fun backgroundAndFullSamplesShareOneBaseline(){
        val t=Counters()
        t.reset(0,true)
        t.observe(sample(10,20),1000,"2026-12")
        val totals=longArrayOf(70,140,15,30,40,80,7)
        t.observe(totals,3000,"2027-01")
        assertEquals(Bytes(20,40),t.speed)
        assertEquals(Totals(Bytes(5,10),Bytes(20,40),Bytes(15,30)),t.month)
        assertEquals(Totals(Bytes(15,30),Bytes(40,80),Bytes(15,30)),t.session)
        t.saved()
        totals[6]=0
        t.observe(totals,4000,"2027-01")
        assertFalse(t.dirty)
        assertEquals(Bytes(),t.speed)
        t.observe(sample(16,42).put("uploadTotal",73).put("downloadTotal",146),5000,"2027-01")
        assertEquals(Bytes(3,6),t.speed)
        assertEquals(Totals(Bytes(16,32),Bytes(42,84),Bytes(15,30)),t.total)
    }

    @Test fun invalidBackgroundSampleDoesNotAdvanceAccounting(){
        val t=Counters()
        t.observe(sample(1,2),1000,"2026-12")
        t.saved()
        for(bad in listOf(LongArray(6),LongArray(8),longArrayOf(3,6,1,2,2,4,-1),
            longArrayOf(3,6,1,2,3,4,0),longArrayOf(3,6,1,-1,2,4,0))){
            assertThrows(IllegalArgumentException::class.java){t.observe(bad,2000,"2027-01")}
        }
        assertFalse(t.dirty)
        assertEquals(t.session,t.month)
        t.observe(longArrayOf(7,14,3,6,4,8,0),3000,"2026-12")
        assertEquals(Bytes(2,4),t.speed)
    }

    private fun row(id:String,failure:String="",dialEpoch:Long=0)=JSONObject()
        .put("id",id).put("metadata",JSONObject().put("host","example.test"))
        .put("failure",failure).put("dialEpoch",dialEpoch)

    @Test fun backgroundDrainOnlyClosesTheReportedSockets(){
        val active=JSONArray().put(row("keep")).put(row("end"))
        val before=recent(JSONObject().put("connections",active),emptyList(),1)
        assertSame(before,mergeClosed(JSONArray(),before,2))
        val closed=JSONArray().put(row("end","dns")).put(row("end","dns")).put(row("short","dns"))
        val after=mergeClosed(closed,before,2)
        assertEquals(listOf("keep","end","short"),after.map{it.id})
        assertSame(before.first(),after.first())
        assertEquals(listOf(1L,1L,2L),after.map{it.epoch})
        assertTrue(after.drop(1).none{it.active})
        val resumed=recent(JSONObject().put("connections",JSONArray().put(row("keep"))),after,2)
        assertEquals(after,resumed)
    }

    @Test fun backgroundFailureGroupsRespectPolicyBoundaries(){
        fun drain(id:String,history:List<Flow>,epoch:Long=1,dial:Long=1)=
            mergeClosed(JSONArray().put(row(id,"dns",dial)),history,epoch)
        val first=drain("a",emptyList())
        assertEquals(first,drain("a",first))
        val grouped=drain("b",first)
        assertEquals("b",grouped.single().id)
        assertEquals(2,grouped.single().attempts)
        assertEquals(2,drain("c",grouped,epoch=2).size)
        assertEquals(2,drain("c",grouped,dial=2).size)
        val success=mergeClosed(JSONArray().put(row("ok")),grouped,1)
        assertEquals(3,drain("c",success).size)
    }

    @Test fun backgroundDrainBoundsHistoryAndPrioritizesLiveSockets(){
        val closed=JSONArray()
        repeat(100){closed.put(row("end-$it"))}
        val history=mergeClosed(closed,emptyList(),1)
        assertEquals(80,history.size)
        assertEquals("end-79",history.last().id)
        val active=JSONArray()
        repeat(399){active.put(row("live-$it"))}
        val before=recent(JSONObject().put("connections",active),emptyList(),1)
        val after=mergeClosed(closed,before,1)
        assertEquals(400,after.size)
        assertEquals(before,after.take(399))
        assertEquals("end-0",after.last().id)
    }
}
