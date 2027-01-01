package dev.roxi.app

import android.content.ActivityNotFoundException
import android.content.Intent
import androidx.core.net.toUri
import android.widget.Toast
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.retain.retain
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

@Composable
private fun SettingSwitch(
    mark: Mark, title: String, explanation: String, checked: Boolean, enabled: Boolean,
    change: (Boolean) -> Unit
) {
    Column(Modifier.panel().toggleable(checked, enabled, Role.Switch, onValueChange = change).padding(18.dp, 14.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Glyph(mark, ink, 26.dp)
            Text(title, Modifier.weight(1f).padding(horizontal = 12.dp), fontSize = 19.sp,
                lineHeight = 24.sp, fontWeight = FontWeight.Bold)
            Switch(checked, null, enabled = enabled)
        }
        Spacer(Modifier.height(9.dp))
        Text(explanation, color = palette.onSurfaceVariant, fontSize = 15.sp, lineHeight = 22.sp)
    }
}

@Composable
internal fun SettingsPage(
    state: UiState, send: (Cmd) -> Unit, traffic: () -> Unit, advanced: () -> Unit,
    troubleshoot: () -> Unit, about: () -> Unit
) {
    Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(22.dp)) {
        SettingSwitch(Mark.Shield, "自动恢复 VPN", "重启或更新后，尝试恢复之前开启的 VPN。手动停止或撤销授权后不恢复。",
            state.recover, !state.switching) { send(Cmd.Recover(it)) }
        Column(Modifier.panel()) {
            MenuRow(Mark.Pie, "流量统计", amount(state.month.sum), onClick = traffic)
            PanelLine()
            MenuRow(Mark.Sliders, "高级设置", onClick = advanced)
            PanelLine()
            MenuRow(Mark.Help, "排查问题", onClick = troubleshoot)
        }
        Column(Modifier.panel()) {
            MenuRow(Mark.Info, "关于 Roxi", BuildConfig.VERSION_NAME, onClick = about)
        }
    }
}

internal fun UiState.monitorStatus(): String = when {
    !probes -> "已暂停"
    status != Status.RUNNING -> "待连接"
    mode == Mode.DIRECT -> "已暂停"
    health == NodeHealth.NO_NETWORK -> "等待网络"
    else -> "运行中"
}

@Composable
internal fun AdvancedPage(state: UiState, send: (Cmd) -> Unit, servers: () -> Unit) {
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(18.dp)) {
        SectionHeading("网络检测")
        SettingSwitch(Mark.Pulse, "主动探测", "关闭后，将暂停自动检测、自适应分流和备用服务器自动切换。",
            state.probes, !state.switching) { send(Cmd.Probes(it)) }
        SectionHeading("当前状态", Modifier.padding(top = 8.dp))
        Column(Modifier.panel()) {
            val monitor = state.monitorStatus()
            StatusLine(Mark.Server, "服务器检测", monitor)
            PanelLine()
            StatusLine(Mark.Branch, "自适应分流", if (state.mode != Mode.RULE) "已暂停" else monitor)
            PanelLine()
            MenuRow(Mark.Update, "自动切换服务器", if (state.autoSwitch) monitor else "未开启",
                !state.switching, onClick = servers)
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Glyph(Mark.Info, palette.onSurfaceVariant, 20.dp)
            Hint("仍可随时手动检查连接", Modifier.padding(start = 9.dp))
        }
    }
}

@Composable
private fun StatusLine(mark: Mark, title: String, value: String) {
    Row(Modifier.fillMaxWidth().heightIn(min = 68.dp).padding(19.dp, 12.dp),
        verticalAlignment = Alignment.CenterVertically) {
        Glyph(mark, ink, 26.dp)
        Text(title, Modifier.weight(1f).padding(horizontal = 16.dp), fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
        Text(value, fontSize = 17.sp)
    }
}

private const val REPOSITORY = "https://github.com/Zsnd/Roxi"

@Composable
internal fun AboutPage(licenses: () -> Unit) {
    val context = LocalContext.current
    fun open(path: String) {
        try {
            context.startActivity(Intent(Intent.ACTION_VIEW, (REPOSITORY + path).toUri()))
        } catch (_: ActivityNotFoundException) {
            Toast.makeText(context, "没有可打开链接的浏览器", Toast.LENGTH_SHORT).show()
        }
    }
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        Spacer(Modifier.height(24.dp))
        Wordmark(large = true)
        Text("版本 ${BuildConfig.VERSION_NAME}", color = palette.onSurfaceVariant, fontSize = 18.sp)
        Column(Modifier.padding(horizontal = 16.dp, vertical = 32.dp).panel()) {
            MenuRow(Mark.Book, "使用说明") { open("/blob/main/android/README.md") }
            PanelLine()
            MenuRow(Mark.Branch, "项目主页") { open("") }
            PanelLine()
            MenuRow(Mark.Package, "下载新版 APK") { open("/releases/latest") }
            PanelLine()
            MenuRow(Mark.File, "开源许可", onClick = licenses)
        }
    }
}

@Composable
internal fun LicensePage() {
    val assets = LocalContext.current.assets
    val licenses = listOf("组件来源" to "SOURCES.txt", "Mihomo" to "Mihomo-LICENSE.txt", "规则库" to "Rules-LICENSE.txt")
    var expanded by retain { mutableStateOf<String?>(null) }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)) {
        licenses.forEach { (title, filename) ->
            item(key = filename) {
                Column(Modifier.panel()) {
                    MenuRow(Mark.File, title) { expanded = if (expanded == filename) null else filename }
                }
            }
            if (expanded == filename) item(key = "content-$filename") {
                val content by produceState("正在读取…", filename) {
                    value = withContext(Dispatchers.IO) {
                        try {
                            assets.open("licenses/$filename").bufferedReader().use { it.readText() }
                        } catch (_: java.io.IOException) { "未在应用内找到许可文件" }
                    }
                }
                SelectionContainer { Text(content, fontSize = 14.sp, lineHeight = 21.sp) }
            }
        }
    }
}
