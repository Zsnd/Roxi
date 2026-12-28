package dev.roxi.app
import org.junit.Test
import org.junit.Assert.*
import org.json.JSONObject
import java.io.File
import java.net.InetAddress

class PolicyTest {
    private val node=Node("Test","node.example",password="testing")
    @Test fun linkAndYaml() {
        val parsed=Profiles.link("hy2://abc%2B1%3Axyz@[2001:db8::1]:9000?sni=host.example&obfs=salamander&obfs-password=abc#Hi%20there")
        assertEquals("abc+1:xyz",parsed.password)
        assertEquals("2001:db8::1",parsed.host)
        assertEquals("Hi there",parsed.name)
        assertEquals("abc",parsed.obfs)
        assertEquals("host.example",Profiles.yaml("server: node.example:443\nauth: test\ntls:\n  sni: host.example","demo").sni)
        for (s in listOf("hy2://xx@node.example?insecure=1","http://node.example","hy2://xx@node.example:0","hy2://x@node.example?obfs=unknown")) {
            assertTrue(runCatching {Profiles.link(s)}.isFailure)
        }
        assertTrue(runCatching {Profiles.yaml("server: node.example:443\nauth: test\ntls:\n  insecure: true","test")}.isFailure)
    }
    @Test fun priorityAndNoInjection() {
        val entries=listOf(Rule("dev.app",true,true),Rule("1.2.3.4",false),Rule("*.site.test",false),Rule("a.site.test",true))
        val rules=Policy.lines(Mode.RULE,entries)
        assertTrue(rules.indexOf("DOMAIN,a.site.test,HY2") in 1 until rules.indexOf("DOMAIN-WILDCARD,*.site.test,DIRECT"))
        assertTrue("IP-CIDR,1.2.3.4/32,DIRECT,no-resolve" in rules)
        assertTrue("PROCESS-NAME,dev.app,HY2" in rules)
        assertTrue(rules.indexOf("PROCESS-NAME,dev.app,HY2")<rules.indexOf("RULE-SET,google,HY2"))
        assertEquals(8,rules.count {it.startsWith("RULE-SET,")})
        assertEquals("MATCH,HY2",rules.last())
        assertEquals("MATCH,DIRECT",Policy.lines(Mode.DIRECT,entries).last())
        assertFalse(Policy.lines(Mode.GLOBAL,entries).any {it.contains("site.test")})
        for (bad in listOf("x.test,REJECT","a.test\nMATCH","1.2.3.4/33","999.1.1.1","*","app/16","0.0.0.0/0,")) {
            assertTrue(bad,runCatching {Policy.lines(Mode.RULE,listOf(Rule(bad,true)))}.isFailure)
        }
    }
    @Test fun googleOverridesDomesticButRespectsManualRules() {
        assertEquals(Provider("google","geosite/google",true,"Google"),Policy.sources.first())
        val host="services.googleapis.cn"
        val rules=Policy.lines(Mode.RULE,emptyList())
        assertFalse(rules.any{it.contains(host)})
        assertEquals(listOf("RULE-SET,google,HY2","RULE-SET,cn-domain,DIRECT"),
            rules.filter{it.startsWith("RULE-SET,")}.take(2))
        val manual=Policy.lines(Mode.RULE,listOf(Rule(host,false)))
        assertTrue(manual.indexOf("DOMAIN,$host,DIRECT") in 0 until manual.indexOf("RULE-SET,google,HY2"))
        for(mode in listOf(Mode.GLOBAL,Mode.DIRECT)){
            assertFalse(Policy.lines(mode,emptyList()).any{it.startsWith("RULE-SET,")})
        }
    }
    @Test fun directIpv4RequiresAWorkingIpv4PathAndNoPublicIpv6Path() {
        fun ip(s:String)=InetAddress.getByName(s)
        val v4=ip("192.168.1.10")
        val v6=ip("2001:db8::123")
        val routes=listOf(ip("0.0.0.0"),ip("::"))
        assertFalse(directIpv4Only(emptyList(),emptyList()))
        assertFalse(directIpv4Only(routes,emptyList()))
        assertFalse(directIpv4Only(listOf(ip("::")),listOf(v4)))
        assertFalse(directIpv4Only(routes,listOf(ip("169.254.1.1"))))
        assertFalse(directIpv4Only(routes,listOf(v6)))
        assertFalse(directIpv4Only(routes,listOf(v4,v6)))
        assertTrue(directIpv4Only(listOf(ip("0.0.0.0")),listOf(v4,v6)))
        assertTrue(directIpv4Only(routes,listOf(v4,ip("fe80::1"),ip("fd00::1"),ip("fc00::1"))))
    }
    @Test fun restoringIpv6ClearsOnlyTheDirectHintOnReload() {
        val dns=listOf("192.0.2.1","2001:db8::53")
        val v4=Uplink(null,dns,"same prefix",directIpv4Only=true)
        val restored=v4.copy(directIpv4Only=false)
        assertNotEquals(v4,restored)
        fun config(net:Uplink)=Policy.config(Profile(node),File("/tmp/a"),24123,"local-test-secret",net.dns,net.directIpv4Only)
        val restricted=config(v4)
        assertTrue(restricted.getBoolean("roxi-direct-ipv4-only"))
        assertFalse(config(restored).getBoolean("roxi-direct-ipv4-only"))
        assertTrue(restricted.getBoolean("ipv6"))
        assertTrue(restricted.getJSONObject("dns").getBoolean("ipv6"))
        assertTrue(restricted.getJSONObject("tun").getJSONArray("inet6-address").length()>0)
        assertEquals("[2001:db8::53]:53",restricted.getJSONObject("dns")
            .getJSONArray("proxy-server-nameserver").getString(1))
    }
    @Test fun multipleUnconfirmedPhysicalLinksKeepBothFamilies() {
        assertFalse(confirmedUplink(2,10L,90L,null))
        assertTrue(confirmedUplink(1,10L,90L,null))
        assertTrue(confirmedUplink(2,10L,10L,null))
        assertTrue(confirmedUplink(2,10L,90L,10L))
    }
    @Test fun configNoLeaks() {
        val cfg=Policy.config(Profile(node),File("/tmp/a"),24123,"long-random-secret-test",listOf("192.0.2.1"))
        assertFalse(cfg.getBoolean("roxi-direct-ipv4-only"))
        assertEquals("127.0.0.1:24123",cfg.getString("external-controller"))
        assertFalse(cfg.getJSONObject("tun").getBoolean("auto-route"))
        assertFalse(cfg.getJSONArray("proxies").getJSONObject(0).getBoolean("skip-cert-verify"))
        assertFalse(cfg.has("mixed-port"))
        val sources=cfg.getJSONObject("rule-providers")
        assertEquals(8,sources.length())
        val google=sources.getJSONObject("google")
        assertEquals("domain",google.getString("behavior"))
        assertEquals(File("/tmp/a","google.mrs").absolutePath,google.getString("path"))
        assertEquals(node,Profiles.decode(Profiles.encode(Profile(node))).node)
    }
}
