package dev.roxi.app
import org.junit.Test
import org.junit.Assert.*
import org.json.JSONObject
import java.io.File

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
        assertTrue(rules.indexOf("PROCESS-NAME,dev.app,HY2")<rules.indexOf("RULE-SET,cn-domain,DIRECT"))
        assertEquals(7,rules.count {it.startsWith("RULE-SET,")})
        assertEquals("MATCH,HY2",rules.last())
        assertEquals("MATCH,DIRECT",Policy.lines(Mode.DIRECT,entries).last())
        assertFalse(Policy.lines(Mode.GLOBAL,entries).any {it.contains("site.test")})
        for (bad in listOf("x.test,REJECT","a.test\nMATCH","1.2.3.4/33","999.1.1.1","*","app/16","0.0.0.0/0,")) {
            assertTrue(bad,runCatching {Policy.lines(Mode.RULE,listOf(Rule(bad,true)))}.isFailure)
        }
    }
    @Test fun configNoLeaks() {
        val cfg=Policy.config(Profile(node),File("/tmp/a"),24123,"long-random-secret-test",listOf("192.0.2.1"))
        assertEquals("127.0.0.1:24123",cfg.getString("external-controller"))
        assertFalse(cfg.getJSONObject("tun").getBoolean("auto-route"))
        assertFalse(cfg.getJSONArray("proxies").getJSONObject(0).getBoolean("skip-cert-verify"))
        assertFalse(cfg.has("mixed-port"))
        assertEquals(7,cfg.getJSONObject("rule-providers").length())
        assertEquals(node,Profiles.decode(Profiles.encode(Profile(node))).node)
    }
}
