package dev.roxi.app

import java.io.File
import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test

class StabilityTest {
    @Test fun recoveryRequiresOptInIntentAndPermissionAndStopsAfterThreeClaims(){
        assertNull(RecoveryIntent().afterStart().claim(1))
        val enabled=RecoveryIntent(enabled=true)
        assertNull(enabled.claim(1))
        val active=enabled.afterStart()
        assertNull(active.stopped().claim(1))
        var claimed=active
        for(n in 1..3){
            claimed=requireNotNull(claimed.claim(n.toLong()))
            assertEquals(n,claimed.attempts)
        }
        assertNull(claimed.claim(600_000L))
        assertEquals(1,claimed.claim(600_001L)?.attempts)
        assertEquals(0,claimed.stopped().afterStart().attempts)
    }

    @Test fun restoringNeverPreparesWithoutIntentBudgetAndAnUnoccupiedNetwork(){
        val active=RecoveryIntent(enabled=true,wanted=true)
        var checked=0
        var prepared=0
        val permission={prepared++;true}
        for(initial in listOf(RecoveryIntent(),active.stopped(),active.copy(attempts=3,since=1))){
            val settings=Recovery(initial,{true},{})
            assertFalse(settings.restore(10,{checked++;true},permission))
            assertFalse(settings.state.wanted)
        }
        assertEquals(0,checked)
        for(vacant in listOf<()->Boolean>({false},{throw SecurityException()})){
            val settings=Recovery(active,{true},{})
            assertFalse(settings.restore(10,vacant,permission))
            assertFalse(settings.state.wanted)
        }
        assertEquals(0,prepared)
        val revoked=Recovery(active,{true},{})
        assertFalse(revoked.restore(10,{true},{false}))
        assertFalse(revoked.state.wanted)
        val sequence=mutableListOf<String>()
        val settings=Recovery(active,{sequence.add("save");true},{})
        assertTrue(settings.restore(10,{sequence.add("check");true},{sequence.add("prepare");true}))
        assertEquals(listOf("save","check","prepare"),sequence)
        assertEquals(1,settings.state.attempts)
    }

    @Test fun allNetworksMustBeKnownPhysicalIncludingNonDefaultAndRecentlyActivatedVpns(){
        val network:(String)->Boolean?={when(it){"wifi","mobile"->true;"vpn"->false;else->null}}
        assertTrue(allPhysical("wifi",listOf("wifi","mobile"),network))
        assertFalse(allPhysical("wifi",listOf("wifi","vpn"),network))
        assertFalse(allPhysical("vpn",listOf("mobile"),network))
        assertFalse(allPhysical("mobile",listOf("unknown"),network))
        assertFalse(allPhysical(null,emptyList(),network))
    }

    @Test fun manualStopAndRevocationTakePriorityOverPendingAutomaticStart(){
        val active=RecoveryIntent(enabled=true,wanted=true)
        val checking=Recovery(active,{true},{})
        var prepared=false
        assertFalse(checking.restore(10,{checking.stop();true},{prepared=true;true}))
        assertFalse(prepared)
        val authorizing=Recovery(active,{true},{})
        assertFalse(authorizing.restore(10,{true},{authorizing.stop();true}))
        assertFalse(authorizing.state.wanted)
    }

    @Test fun failedRecoveryWriteInvalidatesTheOldIntentBeforeAnotherStart(){
        var invalidated=0
        var prepared=0
        fun broken()=Recovery(RecoveryIntent(enabled=true,wanted=true),{false},{invalidated++})
        val settings=broken()
        assertFalse(settings.stop())
        assertEquals(RecoveryIntent(),settings.state)
        assertFalse(settings.restore(10,{true},{prepared++;true}))
        assertFalse(broken().restore(10,{true},{prepared++;true}))
        assertEquals(0,prepared)
        assertEquals(2,invalidated)
    }

    @Test fun dnsOnlyKeepsTunnelButRoutesAndNetworkEpochInvalidateIt(){
        val current=Uplink(null,listOf("192.0.2.1"),"a","boot:1",true,"route")
        val dns=current.copy(dns=listOf("192.0.2.2"),scope="b")
        assertEquals(LinkChange.NONE,current.changeTo(current.copy()))
        assertEquals(LinkChange.DNS,current.changeTo(dns))
        assertEquals(LinkChange.NETWORK,current.changeTo(dns.copy(epoch="boot:2")))
        assertEquals(LinkChange.NETWORK,current.changeTo(dns.copy(path="other")))
        assertEquals(LinkChange.NETWORK,current.changeTo(dns.copy(directIpv4Only=false)))
        assertEquals(listOf("192.0.2.2"),Policy.physicalDns(dns.dns+listOf("192.0.2.2","fdfe:dcba:9876::2","198.18.0.2")))
        val old=UiState(testing=true,diagnosis=Diagnosis(dns="通过"),health=NodeHealth.AVAILABLE,
            status=Status.RUNNING,latency="44 ms",exitDelay="80 ms")
        val fresh=old.withFreshDns()
        assertEquals(Status.RUNNING,fresh.status)
        assertEquals(NodeHealth.UNCHECKED,fresh.health)
        assertEquals(Diagnosis(),fresh.diagnosis)
        assertFalse(fresh.testing)
        assertEquals("—",fresh.exitDelay)
        assertEquals("—",fresh.latency)
        assertEquals(NodeHealth.DIRECT,old.copy(health=NodeHealth.DIRECT).withFreshDns().health)
    }

    @Test fun ipv6DirectTimeoutIsRedactedAndDoesNotDisableAnAvailableStack(){
        val metadata=JSONObject("""{"type":"Tun","network":"tcp","dnsMode":"normal","host":"","destinationIP":"2001:db8::55"}""")
        val event=JSONObject().put("metadata",metadata).put("failure","timeout").put("chains",JSONArray().put("DIRECT"))
        fun observed()=closedEvent(JSONArray().put(event))
        assertFalse(ipv4Evidence(true,true,true,true){error("usable local IPv6 route")})
        assertEquals(Event.IPV6_TIMEOUT,observed())
        assertEquals("IPv6 直连超时",observed()?.label)
        for((key,bad) in listOf("network" to "udp","host" to "example.org","dnsMode" to "fake-ip",
                "destinationIP" to "192.0.2.1","destinationIP" to "::ffff:192.0.2.1")){
            val old=metadata.getString(key)
            metadata.put(key,bad)
            assertEquals(Event.FLOW_FAILED,observed())
            metadata.put(key,old)
        }
        event.put("chains",JSONArray().put("HY2"))
        assertEquals(Event.FLOW_FAILED,observed())
        event.put("failure","")
        assertNull(observed())
        assertFalse(ipv4Evidence(true,true,true,true){error("do not change route preference")})
    }

    @Test fun conflictingIpv6EvidenceNeverSuppressesIpv6OnAmbiguousSocketResults(){
        assertFalse(ipv4Evidence(false,false,false,true){error("IPv6-only link")})
        assertFalse(ipv4Evidence(true,true,true,true){error("dual stack")})
        assertTrue(ipv4Evidence(true,false,false,true){error("known IPv4-only link")})
        for((route,source) in listOf(true to false,false to true,false to false)){
            assertFalse(ipv4Evidence(true,route,source,false){true})
            assertFalse(ipv4Evidence(true,route,source,false){false})
            assertFalse(ipv4Evidence(true,route,source,false){if(it)null else true})
            assertTrue(ipv4Evidence(true,route,source,false){!it})
        }
    }

    @Test fun policyRefreshCarriesOnlyAtomicRulesAndProviders(){
        val profile=Profile(node=Node(password="secret"),rules=listOf(Rule("services.googleapis.cn",false)))
        val payload=Policy.routing(profile,File("rules"))
        assertEquals(setOf("rules","rule-providers"),payload.keys().asSequence().toSet())
        assertEquals(8,payload.getJSONObject("rule-providers").length())
        assertFalse(payload.toString().contains("secret"))
        val array=payload.getJSONArray("rules")
        val lines=List(array.length()){array.getString(it)}
        assertTrue(lines.indexOf("DOMAIN,services.googleapis.cn,DIRECT")<lines.indexOf("RULE-SET,google,HY2"))
        assertTrue(lines.indexOf("RULE-SET,google,HY2")<lines.indexOf("RULE-SET,cn-domain,DIRECT"))
    }

    @Test fun shortFailuresAreVisibleWithoutDuplicateRowsOrRawErrors(){
        val snap=JSONObject("""{"connections":[{"id":"a","metadata":{"host":"one.test"}}],
            "closed":[{"id":"a","metadata":{"host":"one.test","destinationPort":443},"chains":["HY2"],"upload":12,"failure":"timeout","durationMs":34},
            {"id":"b","metadata":{"host":"two.test"},"failure":"private message"},
            {"id":"c","metadata":{"type":"Inner"}}]}""")
        val rows=recent(snap,emptyList())
        assertEquals(listOf("a","b"),rows.map{it.id})
        assertTrue(rows.none{it.active})
        assertEquals(12L,rows.first().up)
        assertEquals(34L,rows.first().durationMs)
        assertEquals("连接超时",rows.first().failure)
        assertEquals("连接失败",rows.last().failure)
        assertEquals(rows,recent(JSONObject(),rows))
        assertEquals(rows,recent(snap,rows))
    }

    @Test fun clearingDrainsShortConnectionsAndKeepsActiveRowsAndAccounting(){
        val active=JSONObject("""{"connections":[{"id":"live","metadata":{"host":"live.test"}}]}""")
        val next=JSONObject("""{"connections":[{"id":"live","metadata":{"host":"live.test"}}],
            "closed":[{"id":"short","metadata":{"host":"short.test"},"failure":"dns"}]}""")
        val state=MutableStateFlow(UiState(flows=recent(next,emptyList())))
        val before=state.value
        assertThrows(UserError::class.java){clearRecent(state){throw java.io.IOException()}}
        assertSame(before,state.value)
        var queued:JSONObject?=next
        clearRecent(state){
            val snapshot=requireNotNull(queued)
            queued=null
            state.value=state.value.copy(flows=recent(snapshot,state.value.flows),speed=Bytes(1,2))
        }
        assertEquals(Bytes(1,2),state.value.speed)
        assertEquals(listOf("live"),state.value.flows.map{it.id})
        assertEquals(state.value.flows,recent(queued?:active,state.value.flows))
    }

    @Test fun onlyConsecutiveFailuresUnderTheSamePolicyAreCombined(){
        fun observed(id:String,code:String="dns",live:Boolean=false)=JSONObject().put(if(live)"connections" else "closed",
            org.json.JSONArray().put(JSONObject().put("id",id).put("metadata",JSONObject().put("host","one.test")
                .put("process","a.b").put("network","tcp").put("destinationPort",443)).put("failure",code)))
        val first=recent(observed("a"),emptyList(),1).single()
        val second=recent(observed("b"),listOf(first),1).single()
        assertEquals(2,second.attempts)
        assertEquals("b",second.id)
        val success=recent(observed("success",""),listOf(second),1)
        assertEquals(3,recent(observed("next"),success,1).size)
        for(other in listOf(first.copy(app="other"),first.copy(network="UDP"),first.copy(exit="代理"),
            first.copy(rule="手动"),first.copy(ruleType="Domain"),first.copy(failure="连接超时"),first.copy(target="two.test:443"),
            first.copy(epoch=2),first.copy(dialEpoch=2))){
            assertEquals(2,recent(observed("next"),listOf(other),1).size)
        }
        val before=recent(observed("open","",true),emptyList(),1)
        val after=recent(observed("open"),before,2)
        assertEquals(1L,after.single().epoch)
        assertEquals(2,recent(observed("new"),after,2).size)
    }

    @Test fun previewUsesDomainOnlyAndPreservesCandidateOrder(){
        assertEquals("services.googleapis.cn",previewHost(" Services.Googleapis.cn. "))
        assertEquals("xn--fsqu00a.test",previewHost("例子.test"))
        for(host in listOf("","*.cn","192.0.2.1","https://example.cn","test.com:443","example.com/path","a..b")){
            assertThrows(UserError::class.java){previewHost(host)}
        }
        val answer=parsePreview("example.cn",JSONObject("""{"matches":["RULE-SET,google,HY2","RULE-SET,cn-domain,DIRECT"],"exit":"HY2","adaptive":false}"""))
        assertTrue(answer.proxy)
        assertFalse(answer.adaptive)
        assertEquals(listOf("Google · 代理","国内域名 · 直连"),answer.candidates)
    }

    @Test fun diagnosticsRequireAnAddressAnswerAndOnlyStoreBoundedEventCodes(){
        assertFalse(hasDnsAnswer(JSONObject("""{"Status":0,"Answer":[{"type":5}]}""")))
        assertFalse(hasDnsAnswer(JSONObject("""{"Status":3,"Answer":[{"type":1}]}""")))
        assertTrue(hasDnsAnswer(JSONObject("""{"Status":0,"Answer":[{"type":5},{"type":1}]}""")))
        var history=emptyList<TimelineItem>()
        repeat(75){history=history.addEvent(TimelineItem(it*1000L,Event.CONFIG))}
        assertEquals(60,history.size)
        assertEquals("1 秒前",history.first().age(75_000L))
        assertEquals("1 分钟前",history.last().age(75_000L))
    }

    @Test fun copiedTimelineAllowsOnlyVersionRelativeTimeAndEventLabels(){
        val state=UiState(node=Node(host="host.test",password="secret"),version="2026-12-28",
            message="device",events=listOf(TimelineItem(12345678L,Event.START)))
        assertEquals("当前规则 2026-12-28\n5 秒前  VPN 已启动",state.timelineReport(12350678L))
        assertEquals("内置",ruleVersion("内置"))
        assertEquals("aabbccdd",ruleVersion("aabbccdd"))
        for(bad in listOf("secret","2026-13-55","/private/abcd1234","2026-12-28\nhost.test")){
            assertEquals("当前规则 未知\n5 秒前  VPN 已启动",state.copy(version=bad).timelineReport(12350678L))
        }
    }
}
