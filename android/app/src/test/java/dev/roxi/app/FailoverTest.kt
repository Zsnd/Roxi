package dev.roxi.app

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test

class FailoverTest {
    private val primary=Node(host="one.example.org",password="primary")
    private val secondary=Node(host="two.example.org",password="second",sni="test.example.org")
    private val last=Node(host="three.example.org",password="third")
    private val profile=Profile(node=primary,backups=listOf(secondary,last),autoSwitch=true)
    private val queue=Failover()
    private val cancelled=mutableListOf<Long>()

    private fun result(ok:Boolean?=false,p:Profile=profile,allowed:Boolean=true)=
        queue.observe(p,ok,allowed,1000){cancelled.add(it)}

    @Test fun disabledDirectAndUnavailableResultsNeverTriggerSearch(){
        repeat(3) {
            assertFalse(result(p=profile.copy(autoSwitch=false)))
            assertFalse(result(p=profile.copy(mode=Mode.DIRECT)))
            assertFalse(result(allowed=false))
            assertFalse(result(p=profile.copy(backups=emptyList())))
            assertFalse(result())
            assertFalse(result(null))
            assertFalse(result())
            assertFalse(result(true))
        }
        assertFalse(queue.due(999_999))
        assertNull(queue.next())
    }

    @Test fun twoConfirmedFailuresTrySparesOnceInOrder(){
        assertFalse(result())
        assertFalse(queue.due(5999))
        assertTrue(queue.due(6000))
        assertTrue(result())
        assertFalse(queue.due(6000))
        val (a,first)=queue.next()!!
        assertSame(secondary,first)
        assertNull(queue.next())
        assertFalse(result())
        assertTrue(queue.complete(a,false))
        val (b,second)=queue.next()!!
        assertSame(last,second)
        assertTrue(b>a)
        assertFalse(queue.complete(a,true))
        assertTrue(queue.complete(b,true))
        assertNull(queue.next())
        assertFalse(result())
    }

    @Test fun oldResultsCannotSwitchAfterRecoveryOrCancellation(){
        for(health in listOf(true,null,false)){
            assertFalse(result())
            assertTrue(result())
            val (id,_)=queue.next()!!
            if(health==false) assertEquals(id,queue.cancel())
            else {
                assertFalse(result(health))
                assertEquals(id,cancelled.last())
            }
            assertFalse(queue.complete(id,true))
            assertNull(queue.next())
        }
    }

    @Test fun backupPayloadContainsOnlyTheSelectedNodeAndItsTrustSettings(){
        val payload=Policy.backupProbe(secondary,71,"test-token")
        val obj=JSONObject(payload)
        assertEquals(secondary.host,obj.getString("server"))
        assertEquals(secondary.sni,obj.getString("sni"))
        assertEquals(secondary.password,obj.getString("password"))
        assertEquals(71L,obj.getLong("id"))
        assertFalse(obj.getBoolean("skip-cert-verify"))
        assertTrue(obj.getString("ca").isEmpty())
        assertFalse(payload.contains(primary.password))
        assertFalse(payload.contains(last.host))
    }
}
