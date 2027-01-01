package dev.roxi.app

import java.net.HttpURLConnection
import java.net.InetAddress
import java.net.ServerSocket
import java.net.URL
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test

class Hy2HealthTest {
    private fun reply(current:Boolean,fresh:Boolean,reconnected:Boolean=false)=JSONObject()
        .put("current",current).put("fresh",fresh).put("reconnected",reconnected).put("fresh_ms",413)

    @Test fun newConnectionIsIndependentOfCurrentSession(){
        val healthy=Hy2Health(reply(true,true))
        assertTrue(healthy.usable)
        assertEquals("413 ms",healthy.handshake)
        assertNull(healthy.event(NodeHealth.AVAILABLE))
        assertEquals(Event.RECOVERED,healthy.event(NodeHealth.UNREACHABLE))

        val keep=Hy2Health(reply(true,false))
        assertTrue(keep.usable)
        assertEquals("失败",keep.handshake)
        assertEquals("可用",keep.session)
        assertEquals(Event.FRESH_FAILED,keep.event(NodeHealth.AVAILABLE))
        assertNull(keep.event(NodeHealth.CURRENT_ONLY))
        assertEquals(NodeHealth.CURRENT_ONLY,NodeHealth.AVAILABLE.afterHandshake(keep.usable,keep.fresh))
        assertEquals(Event.FRESH_RECOVERED,healthy.event(NodeHealth.CURRENT_ONLY))

        val switched=Hy2Health(reply(false,true,true))
        assertTrue(switched.usable)
        assertEquals("已自动重连",switched.session)
        assertEquals(Event.RECONNECTED,switched.event(NodeHealth.UNREACHABLE))
        val unavailable=Hy2Health(reply(false,false))
        assertFalse(unavailable.usable)
        assertEquals(Event.HANDSHAKE_FAILED,unavailable.event(NodeHealth.AVAILABLE))
    }

    @Test fun controllerMustConfirmExactlyTheRequiredSwitch(){
        for(invalid in listOf(reply(false,true,false),reply(false,false,true),
            reply(true,false,true),reply(true,true,true),reply(true,true).put("fresh_ms",-1))){
            assertThrows(IllegalArgumentException::class.java){Hy2Health(invalid)}
        }
        assertEquals(NodeHealth.CHECK_FAILED,NodeHealth.AVAILABLE.afterHandshake(null))
        assertEquals(NodeHealth.DIRECT,NodeHealth.DIRECT.afterHandshake(null))
    }

    @Test fun automaticChecksRequireRunningVpnAndRespectOptOutAndCooldown(){
        val ready=UiState(status=Status.RUNNING)
        assertTrue(ready.healthDue(true,90_000))
        assertTrue(ready.copy(mode=Mode.GLOBAL).healthDue(true,90_000))
        assertFalse(ready.healthDue(true,89_999))
        assertFalse(ready.healthDue(false,90_000))
        for(blocked in listOf(ready.copy(probes=false),ready.copy(testing=true),ready.copy(mode=Mode.DIRECT),
            ready.copy(status=Status.STOPPED),ready.copy(status=Status.STOPPING),ready.copy(status=Status.STARTING))){
            assertFalse(blocked.healthDue(true,180_000))
        }
    }

    @Test fun unreadableCheckDoesNotReportADisconnectedNode(){
        val unknown:Hy2Health?=null
        assertEquals("未检测",unknown.exitResult(null,"未检测"))
        assertEquals(Event.CHECK_FAILED.label,unknown.testError())
        val unavailable=Hy2Health(reply(false,false))
        assertEquals("未连接",unavailable.exitResult(null,"未检测"))
        assertEquals("节点连接失败，请检查网络或配置",unavailable.testError())
    }

    @Test fun clearOldExitDelayBeforeACancellableExitTest(){
        val switched=Hy2Health(reply(false,true,true))
        assertEquals("—",switched.retainedExitDelay("120 ms"))
        assertEquals("—",Hy2Health(reply(false,false)).retainedExitDelay("120 ms"))
        assertEquals("—",null.retainedExitDelay("120 ms"))
        val kept=Hy2Health(reply(true,false))
        assertEquals("120 ms",kept.retainedExitDelay("120 ms"))
        assertNull(kept.testError())
        assertEquals("95 ms",switched.exitResult("95 ms","未检测"))
        assertEquals("88 ms",kept.exitResult(null,"88 ms"))
        assertEquals("失败",kept.exitResult(null,"未检测"))
    }

    @Test fun controllerChecksBothConnectionsInOneAuthenticatedRequest(){
        val api=LocalApi()
        ServerSocket(api.port,1,InetAddress.getByName("127.0.0.1")).use { server->
            server.soTimeout=3000
            val request=api.healthRequest()
            val task=FutureTask{request.execute()}
            Thread(task).start()
            server.accept().use { client->
                client.soTimeout=3000
                val input=client.getInputStream().bufferedReader()
                assertEquals("POST /proxies/HY2/health HTTP/1.1",input.readLine())
                val headers=generateSequence{input.readLine()}.takeWhile{it.isNotEmpty()}
                assertTrue(headers.any{it.equals("Authorization: Bearer ${api.token}",ignoreCase=true)})
                val json=reply(false,true,true).toString()
                client.getOutputStream().write(("HTTP/1.1 200 OK\r\nContent-Length: ${json.length}\r\n"+
                    "Connection: close\r\n\r\n$json").toByteArray())
            }
            assertTrue(task.get(3,TimeUnit.SECONDS)?.reconnected==true)
        }
    }

    @Test fun cancelledOrMalformedRequestsCannotReportRecovery(){
        var calls=0
        var disconnected=false
        val connection=object:HttpURLConnection(URL("http://127.0.0.1/")){
            override fun connect()=Unit
            override fun disconnect(){disconnected=true}
            override fun usingProxy()=false
            override fun getResponseCode():Int{calls++;return 200}
            override fun getInputStream()="""{"reconnected":true}""".byteInputStream()
        }
        val cancelled=HealthRequest(connection)
        cancelled.cancel()
        assertTrue(disconnected)
        assertNull(cancelled.execute())
        assertEquals(0,calls)
        assertNull(HealthRequest(connection).execute())
        assertEquals(1,calls)
    }
}
