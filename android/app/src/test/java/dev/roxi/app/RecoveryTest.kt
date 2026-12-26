package dev.roxi.app

import java.io.IOException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executor
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test

class RecoveryTest {
    private fun sample(upload:Long)=JSONObject()
        .put("uploadTotal",upload).put("downloadTotal",0)
        .put("proxyUploadTotal",upload).put("proxyDownloadTotal",0)
        .put("directUploadTotal",0).put("directDownloadTotal",0)

    @Test fun failedTrafficWritesNeverStopTheTunnelAndRetainDeltas(){
        var attempts=0
        var warnings=0
        var saved:String?=null
        val traffic=TrafficStore({null},{
            if(++attempts<=5)throw IOException("disk full")
            saved=it
        },{false},{warnings++})
        val monitor=SessionMonitor(traffic)
        traffic.counts.reset(0,true)
        for(i in 1L..75L){
            assertTrue(monitor.poll(i*1000){traffic.counts.observe(sample(i),i*1000)})
        }
        assertEquals(5,attempts)
        assertEquals(1,warnings)
        assertTrue(traffic.counts.dirty)
        assertTrue(monitor.poll(76000){traffic.counts.observe(sample(76),76000)})
        assertEquals(76L,Counters(requireNotNull(saved)).total.proxy.up)
        assertFalse(traffic.counts.dirty)
        repeat(4){assertTrue(monitor.poll(78000){throw IOException()})}
        assertFalse(monitor.poll(78000){throw IOException()})
    }

    @Test fun damagedTrafficIsIsolatedOrKeptUntouched(){
        for(recovered in listOf(true,false)){
            var saves=0
            var isolates=0
            val traffic=TrafficStore({
                if(!recovered)throw java.security.GeneralSecurityException()
                "bad-json"
            },{saves++},{isolates++;recovered},{})
            assertEquals(1,isolates)
            assertEquals(Totals(),traffic.counts.total)
            traffic.counts.observe(sample(31),1000)
            traffic.persist(1000,true)
            assertEquals(if(recovered)1 else 0,saves)
            assertEquals(31L,traffic.counts.total.proxy.up)
        }
    }

    @Test fun disabledDuplicateCannotShadowActiveRule(){
        val on=Rule("a.example",false)
        val off=on.copy(enabled=false)
        val both=listOf(off,on).toggle(Cmd.EnableRule(on.copy(),false))
        assertTrue(both.none{it.enabled})
        assertEquals(listOf(off,on),both.toggle(Cmd.EnableRule(both[1],true)))
    }

    @Test fun staleSwitchEventsOnlyTouchTheirTarget(){
        val a=Rule("a.example",true)
        val b=Rule("b.example",false)
        val changes=listOf(a,b).toggle(Cmd.EnableRule(a,false)).toggle(Cmd.EnableRule(b,false))
        assertTrue(changes.none { it.enabled })
        val after=changes.toggle(Cmd.EnableRule(a,true))
        assertEquals(listOf(a,b.copy(enabled=false)),after)
        assertThrows(UserError::class.java){after.edit(Cmd.EditRule(b,null))}
        assertEquals(listOf(a),after.edit(Cmd.EditRule(b.copy(enabled=false),null)))
        assertThrows(UserError::class.java){listOf(a).toggle(Cmd.EnableRule(b,false))}
    }

    @Test fun handshakeAndTunnelHaveDistinctStatus(){
        val checking=initialHealth(true,Mode.RULE)
        assertEquals(NodeHealth.CHECKING,checking)
        val failed=checking.afterHandshake(false)
        assertEquals(NodeHealth.UNREACHABLE,failed)
        assertEquals(NodeHealth.AVAILABLE,failed.afterHandshake(true))
        assertEquals(NodeHealth.DIRECT,initialHealth(true,Mode.DIRECT).afterHandshake(false))
        assertEquals(NodeHealth.NO_NETWORK,initialHealth(false,Mode.GLOBAL).afterHandshake(true))
    }

    @Test fun sameSubnetCannotReuseAGrantAfterReconnectOrReboot(){
        fun network(handle:Long,boot:Int?)=digest("same node and subnet|"+networkEpoch(handle,boot))
        assertEquals(network(11,5),network(11,5))
        assertNotEquals(network(11,5),network(12,5))
        assertNotEquals(network(11,5),network(11,6))
        assertNotEquals(network(11,5),network(11,null))
        assertEquals(network(11,null),network(11,null))
    }

    @Test fun blockedImportTimesOutAndCannotOverwriteTheNextDraft(){
        val answers=LinkedBlockingQueue<Result<Node>>()
        val aborted=CountDownLatch(1)
        val started=CountDownLatch(1)
        val release=CountDownLatch(1)
        val exited=CountDownLatch(1)
        ImportWorker(Executor{it.run()}, {answers.add(it)},500).use { worker->
            try{
                worker.submit({aborted.countDown()}){
                    started.countDown()
                    while(release.count>0){
                        try{release.await(3,TimeUnit.SECONDS)}catch(_:InterruptedException){}
                    }
                    exited.countDown()
                    Node("old")
                }
                assertTrue(started.await(3,TimeUnit.SECONDS))
                assertTrue(aborted.await(3,TimeUnit.SECONDS))
                assertTrue(answers.poll(2,TimeUnit.SECONDS)!!.exceptionOrNull() is UserError)
                worker.submit{Node("new")}
                assertEquals("new",answers.poll(2,TimeUnit.SECONDS)!!.getOrThrow().name)
            }finally{release.countDown()}
            assertTrue(exited.await(2,TimeUnit.SECONDS))
            assertNull(answers.poll(100,TimeUnit.MILLISECONDS))
        }
    }
}
