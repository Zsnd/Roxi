package dev.roxi.app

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
}
