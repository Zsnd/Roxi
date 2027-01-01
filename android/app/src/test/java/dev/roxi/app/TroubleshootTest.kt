package dev.roxi.app

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test

class TroubleshootTest {
    private fun row(target: String) = Flow("1", target, "dev.example", "TCP", "代理", "默认出口", 0, 0, false)

    @Test fun ruleFromTrafficUsesOnlyTheExactHostAndStartsWithProxy() {
        val sample = JSONObject("""{"connections":[{"id":"a","chains":["DIRECT"],
            "metadata":{"host":"Video.Example.COM.","destinationPort":"443","network":"tcp"}}]}""")
        val flow = recent(sample, emptyList()).single()
        assertEquals("Video.Example.COM.:443", flow.target)
        assertEquals("video.example.com", flow.ruleDomain())
        val rule = requireNotNull(flow.ruleForEditing(emptyList()))
        assertEquals(Rule("video.example.com", proxy = true), rule)
        assertTrue("DOMAIN,video.example.com,HY2" in Policy.lines(Mode.RULE, listOf(rule)))
        assertEquals("xn--fsqu00a.test", row("例子.test:8443").ruleDomain())
    }

    @Test fun noRuleShortcutForAddressesPatternsLocalNamesOrMalformedTargets() {
        for (target in listOf("192.0.2.1:443", "[2001:db8::1]:443", "2001:db8::1", "localhost:80",
            "printer.lan:80", "host.home.arpa:53", "office.local:80", "example.com:0",
            "example.com:65536", "example.com:443:80", "example.com:tls", "example.com:",
            "*.example.com:443", "+.example.com:443", "https://example.com:443", "abc@example.com:443",
            "a.example.com/path:80", "example..com:443", "host.test\n:443", ":443")) {
            assertNull(target, row(target).ruleForEditing(emptyList()))
        }
    }

    @Test fun matchingExactRuleIsEditedByIdentityWithoutChangingItsEnabledState() {
        val flow = row("docs.example.com:443")
        val app = Rule("docs.example.com", proxy = false, isApp = true)
        val suffix = Rule("+.example.com", proxy = false)
        val disabled = Rule("docs.example.com", proxy = true, enabled = false)
        val active = Rule("DOCS.example.com.", proxy = false)
        assertEquals(Rule("docs.example.com", proxy = true), flow.ruleForEditing(listOf(app, suffix)))
        assertSame(disabled, flow.ruleForEditing(listOf(app, suffix, disabled)))
        assertSame(active, flow.ruleForEditing(listOf(app, suffix, disabled, active)))
    }

    private val successful = Diagnosis(network = "可用", ping = "不可测", session = "可用",
        handshake = "98 ms", dns = "通过", primary = "125 ms", backup = "未检测")
    private val running = UiState(node = Node(), status = Status.RUNNING, diagnosis = successful)

    @Test fun queuedManualCheckFollowsBothScreensAndRunsOnceWhenIdle() {
        for (transition in listOf(Status.STARTING, Status.STOPPING)) {
            val commands = mutableListOf<Cmd>()
            var requested = true
            fun render(page: Page, state: UiState) {
                requested = state.dispatchPendingCheck(page, requested) { commands.add(it) }
            }
            val switching = running.copy(status = transition)
            assertTrue(switching.connectionFinding(requested).note.contains("自动检查"))
            render(Page.Check, switching)
            render(Page.Diagnosis, switching)
            val settled = if (transition == Status.STARTING) running else running.copy(status = Status.STOPPED)
            val probing = settled.copy(testing = true)
            render(Page.Diagnosis, probing)
            render(Page.Check, probing)
            assertTrue(requested)
            assertTrue(commands.isEmpty())
            val readyPage = if (transition == Status.STARTING) Page.Diagnosis else Page.Check
            render(readyPage, settled)
            assertFalse(requested)
            render(Page.Check, settled)
            render(Page.Diagnosis, probing)
            render(Page.Diagnosis, settled)
            assertEquals(listOf(Cmd.Test), commands)
        }
    }

    @Test fun leavingDiagnosticsCancelsQueuedCheckAndMissingServerNeverStartsOne() {
        val commands = mutableListOf<Cmd>()
        val send: (Cmd) -> Unit = { commands.add(it) }
        val probing = running.copy(testing = true)
        var pending = probing.dispatchPendingCheck(Page.Check, true, send)
        pending = probing.dispatchPendingCheck(Page.Diagnosis, pending, send)
        assertTrue(pending)
        pending = probing.dispatchPendingCheck(Page.Troubleshoot, pending, send)
        assertFalse(pending)
        running.dispatchPendingCheck(Page.Check, pending, send)
        val empty = UiState()
        empty.dispatchPendingCheck(Page.Check, true, send)
        assertTrue(empty.connectionFinding(requested = true).offerServer)
        assertTrue(commands.isEmpty())
    }

    @Test fun successfulServerProbeDoesNotImplyThatVpnIsEnabledOrProxied() {
        assertTrue(running.connectionFinding().passed)
        val isolated = running.copy(diagnosis = successful.copy(dns = "未检测"))
        assertFalse(isolated.connectionFinding().passed)
        assertTrue(isolated.connectionFinding().note.contains("DNS"))
        assertTrue(isolated.copy(status = Status.STOPPED).connectionFinding().note.contains("VPN 未开启"))
        assertTrue(isolated.copy(mode = Mode.DIRECT).connectionFinding().note.contains("全部直连"))
        assertFalse(running.copy(testing = true).connectionFinding().passed)
        assertFalse(running.copy(status = Status.STOPPING).connectionFinding().passed)
        assertFalse(running.copy(diagnosis = Diagnosis()).connectionFinding().passed)
    }

    @Test fun unusableServerAndMissingNetworkRequireDifferentActions() {
        val lost = running.copy(diagnosis = Diagnosis(network = "无可用网络")).connectionFinding()
        assertFalse(lost.passed)
        assertFalse(lost.offerServer)
        val down = running.copy(diagnosis = Diagnosis(network = "可用", session = "失败",
            handshake = "失败", primary = "跳过", dns = "跳过")).connectionFinding()
        assertTrue(down.offerServer)
        assertTrue(down.note.contains("VPN 仍在运行"))
        val unknown = running.copy(diagnosis = Diagnosis(network = "可用", session = "检测失败")).connectionFinding()
        assertFalse(unknown.passed)
        assertFalse(unknown.offerServer)
    }

    @Test fun failedNewHandshakeKeepsCurrentConnectionAndDnsFailureIsNotHiddenByHttpSuccess() {
        val current = running.copy(diagnosis = successful.copy(handshake = "失败")).connectionFinding()
        assertFalse(current.passed)
        assertFalse(current.offerServer)
        assertTrue(current.note.contains("当前连接仍可用"))
        val dns = running.copy(diagnosis = successful.copy(dns = "失败")).connectionFinding()
        assertFalse(dns.passed)
        assertTrue(dns.title.contains("DNS"))
    }

    @Test fun primaryFailureDistinguishesUntestedReachableAndFailedBackup() {
        val mainFailed = successful.copy(primary = "失败")
        val only = running.copy(diagnosis = mainFailed).connectionFinding()
        assertFalse(only.passed)
        assertFalse(only.offerServer)
        val fallback = running.copy(diagnosis = mainFailed.copy(backup = "71 ms")).connectionFinding()
        assertTrue(fallback.passed)
        assertTrue(fallback.title.contains("备用站"))
        val both = running.copy(diagnosis = mainFailed.copy(backup = "失败")).connectionFinding()
        assertFalse(both.passed)
        assertTrue(both.offerServer)
    }
}
