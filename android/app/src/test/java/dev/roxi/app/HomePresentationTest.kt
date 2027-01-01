package dev.roxi.app

import org.junit.Assert.*
import org.junit.Test

class HomePresentationTest {
    private val online = UiState(node = Node(host = "one.example"), status = Status.RUNNING,
        health = NodeHealth.AVAILABLE)

    @Test fun onboardingIsDistinctFromAnAuthorizationRetry() {
        assertEquals("添加第一台服务器", UiState().homeStatus(true).title)
        val saved = online.copy(status = Status.STOPPED)
        assertEquals("未连接", saved.homeStatus(false).title)
        assertEquals("VPN 未开启", saved.homeStatus(true).title)
        assertEquals("已连接", online.homeStatus(true).title)
    }

    @Test fun deletingLastServerKeepsNonDefaultRoutingVisibleBeforeStartingAgain() {
        val node = Node(host = "one.example")
        for (mode in Mode.entries) {
            val saved = UiState(node = node, mode = mode)
            val empty = Profile(node, mode).changeServer(Cmd.DeleteServer(node, saved.serverRevision), saved)
            assertNull(empty.node)
            assertEquals(mode, empty.mode)
            val setup = saved.copy(node = empty.node, mode = empty.mode).homeStatus(false)
            if (mode == Mode.RULE) assertNull(setup.setupMode) else assertEquals(mode, setup.setupMode)
            assertNull(saved.homeStatus(false).setupMode)
        }
        val warning = requireNotNull(Mode.DIRECT.startWarning)
        assertTrue(warning.contains("全部直连"))
        assertTrue(warning.contains("不经过代理服务器"))
        assertNull(Mode.RULE.startWarning)
        assertNull(Mode.GLOBAL.startWarning)
    }

    @Test fun reachabilityIsNotVpnOwnership() {
        val failure = online.copy(health = NodeHealth.UNREACHABLE)
        assertTrue(failure.homeStatus(false).issue)
        assertEquals("服务器不可用", failure.homeStatus(false).title)
        assertEquals("正在断开", failure.copy(status = Status.STOPPING).homeStatus(false).title)
        assertEquals("正在连接", failure.copy(status = Status.STARTING).homeStatus(false).title)
        val retained = online.copy(health = NodeHealth.CURRENT_ONLY).homeStatus(false)
        assertEquals("已连接", retained.title)
        assertTrue(retained.issue)
        assertTrue(retained.detail.contains("当前连接可用"))
    }

    @Test fun noNetworkAndDirectAreNotServerOutages() {
        val direct = online.copy(mode = Mode.DIRECT, health = NodeHealth.DIRECT)
        assertEquals("全部直连", direct.homeStatus(false).title)
        assertFalse(direct.homeStatus(false).issue)
        assertEquals("已暂停", direct.monitorStatus())
        assertEquals("等待网络", direct.copy(health = NodeHealth.NO_NETWORK).homeStatus(false).title)
    }

    @Test fun aStaleProbeIsNotAHealthGuarantee() {
        val paused = online.copy(probes = false)
        assertEquals("已暂停", paused.monitorStatus())
        assertEquals("VPN 已开启", paused.homeStatus(false).title)
        assertEquals("正在验证", online.copy(health = NodeHealth.CHECKING).homeStatus(false).title)
        assertEquals("运行中", online.monitorStatus())
        assertEquals("待连接", online.copy(status = Status.STOPPED).monitorStatus())
    }

    @Test fun totalsIncludeOtherExitBytes() {
        val totals = Totals(Bytes(10, 5), Bytes(3, 9), Bytes(6, 8))
        assertEquals(41L, totals.sum)
        assertEquals("41 B", amount(totals.sum))
    }
}
