package dev.roxi.app

import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.LocalActivity
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.retain.retain
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable
internal fun ImportButtons(modifier: Modifier, send: (Cmd) -> Unit, enabled: Boolean = true) {
    Row(modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        for ((text, icon, action) in listOf(
            Triple("扫码", Mark.Scan, Cmd.ScanQr), Triple("粘贴", Mark.Clipboard, Cmd.ImportLink),
            Triple("YAML", Mark.File, Cmd.ImportYaml)
        )) {
            FilledTonalButton(
                onClick = { send(action) }, enabled = enabled, modifier = Modifier.weight(1f).heightIn(min = 48.dp),
                colors = ButtonDefaults.filledTonalButtonColors(
                    containerColor = palette.primaryContainer, contentColor = palette.onPrimaryContainer),
                shape = fieldShape, contentPadding = PaddingValues(6.dp)
            ) {
                Glyph(icon, side = 18.dp)
                Spacer(Modifier.width(4.dp))
                Text(text, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

@Composable
private fun NodeField(
    label: String, input: String, hint: String = "", reviewing: Boolean = false,
    keyboard: KeyboardType = KeyboardType.Ascii, secret: Boolean = false, invalid: Boolean = false,
    enabled: Boolean, edit: (String) -> Unit
) {
    var revealed by remember { mutableStateOf(false) }
    if (secret) {
        val lifecycle = (LocalActivity.current as? ComponentActivity)?.lifecycle
        DisposableEffect(lifecycle) {
            val observer = LifecycleEventObserver { _, event ->
                if (event == Lifecycle.Event.ON_PAUSE) revealed = false
            }
            lifecycle?.addObserver(observer)
            onDispose { lifecycle?.removeObserver(observer) }
        }
    }
    val align = if (reviewing) TextAlign.Start else TextAlign.End
    val valueInk = when {
        invalid -> palette.error
        !enabled -> palette.outline
        reviewing || secret -> palette.onSurface
        else -> palette.onSurfaceVariant
    }
    BasicTextField(
        value = input, onValueChange = edit, enabled = enabled, singleLine = true,
        modifier = Modifier.fillMaxWidth().semantics { contentDescription = label },
        textStyle = TextStyle(fontSize = 17.sp, color = valueInk, textAlign = align),
        cursorBrush = SolidColor(palette.primary),
        visualTransformation = if (secret && !revealed) PasswordVisualTransformation()
            else VisualTransformation.None,
        keyboardOptions = KeyboardOptions(
            keyboardType = if (secret) KeyboardType.Password else keyboard,
            imeAction = ImeAction.Next, autoCorrectEnabled = false
        ),
        decorationBox = { field ->
            Row(Modifier.fillMaxWidth().heightIn(min = if (reviewing) 56.dp else 53.dp)
                .padding(start = 18.dp, end = if (secret) 8.dp else 18.dp, top = 4.dp, bottom = 4.dp),
                verticalAlignment = Alignment.CenterVertically) {
                Text(label, modifier = if (reviewing) Modifier.fillMaxWidth(.4f) else Modifier.widthIn(max = 146.dp),
                    fontSize = 17.sp, fontWeight = FontWeight.SemiBold,
                    color = if (invalid) palette.error else palette.onSurface)
                Spacer(Modifier.width(6.dp))
                Box(Modifier.weight(1f), contentAlignment = if (reviewing) Alignment.CenterStart else Alignment.CenterEnd) {
                    if (input.isEmpty() && hint.isNotEmpty()) {
                        Text(hint, Modifier.fillMaxWidth(), fontSize = 16.sp, textAlign = align,
                            maxLines = 1, overflow = TextOverflow.Ellipsis, color = palette.onSurfaceVariant)
                    }
                    field()
                }
                if (secret) {
                    Tool(if (revealed) Mark.Eye else Mark.Hidden, if (revealed) "隐藏$label" else "显示$label",
                        enabled, ink) { revealed = !revealed }
                }
            }
        }
    )
}

internal val Mode.startWarning: String?
    get() = if (this == Mode.DIRECT) "当前为「全部直连」，启动 VPN 后流量不经过代理服务器。" else null

@Composable
internal fun NodeEditor(
    state: UiState, node: Node, original: Node?, imported: Boolean, saving: Boolean, target: EditTarget,
    change: (Node) -> Unit, send: (Cmd) -> Unit, certificate: Boolean, importedCa: String?,
    openCertificate: (Boolean) -> Unit, save: (Boolean) -> Unit
) {
    val window = LocalActivity.current?.window
    DisposableEffect(window) {
        val flag = WindowManager.LayoutParams.FLAG_SECURE
        val owned = window != null && (window.attributes.flags and flag) == 0
        if (owned) window?.addFlags(flag)
        onDispose { if (owned) window?.clearFlags(flag) }
    }
    val focus = LocalFocusManager.current
    var expanded by retain { mutableStateOf(original != null && !imported) }
    val validPort = (node.port.toIntOrNull() ?: 0) in 1..65535
    val needsCa = node.ca == SELECT_CA
    val editable = !saving && target != EditTarget.MISSING
    if (certificate) {
        CertificatePage(node, importedCa, editable, state.readingCa || state.draft != null,
            { send(Cmd.ImportCa(node)) }) {
            change(it)
            openCertificate(false)
        }
        return
    }
    val ready = editable && !needsCa && node.host.isNotBlank() && node.password.isNotBlank() &&
        validPort && !state.switching
    val promoted = target == EditTarget.PROMOTED
    val active = promoted || target == EditTarget.CURRENT
    val canStart = active && state.status == Status.STOPPED
    var confirmStart by remember(state.serverRevision, state.status) { mutableStateOf<Boolean?>(null) }
    fun submit(start: Boolean) {
        focus.clearFocus()
        if (original != null && (imported || promoted)) confirmStart = start else save(start)
    }
    confirmStart?.let { start ->
        AlertDialog(onDismissRequest = { confirmStart = null },
            title = { Text(if (promoted) "修改当前服务器？" else "替换服务器配置？") },
            text = { Text(buildString {
                if (promoted) append("这台备用服务器已切换为当前服务器。")
                append(if (imported) "导入的配置" else "本次修改")
                append("将覆盖「${original?.confirmationLabel}」。")
                if (promoted && state.status == Status.RUNNING) append("现有连接可能短暂中断。")
                if (imported) append("要保留原配置，请返回服务器列表后再导入。")
            }) },
            confirmButton = {
                TextButton(onClick = { confirmStart = null; save(start) }, enabled = ready && (!start || canStart)) {
                    Text("确认替换")
                }
            },
            dismissButton = { TextButton(onClick = { confirmStart = null }) { Text("取消") } })
    }
    val newBackup = original == null && !active && !imported
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())
        .padding(horizontal = 16.dp).padding(top = 10.dp, bottom = 24.dp)) {
        if (imported) {
            Row(Modifier.padding(start = 6.dp, top = 6.dp, bottom = 22.dp),
                verticalAlignment = Alignment.CenterVertically) {
                ServerCheck()
                Spacer(Modifier.width(12.dp))
                Text("已读取配置，请核对服务器信息", color = palette.onSurfaceVariant,
                    fontSize = 17.sp, fontWeight = FontWeight.Medium)
            }
        }
        if (newBackup) ImportButtons(Modifier.padding(bottom = 12.dp), send, editable)
        when {
            target == EditTarget.MISSING && !saving -> "服务器列表已变化，请返回重新选择。"
            promoted -> "正在编辑的服务器已切换为当前服务器。保存时将再次确认。"
            target == EditTarget.BACKUP && original != null -> "正在编辑备用服务器，保存后不影响当前连接。"
            !active && original == null -> "新服务器将保存为备用，当前服务器保持不变。"
            else -> null
        }?.let { note ->
            Text(note, Modifier.padding(start = 4.dp, bottom = 12.dp), fontSize = 14.sp,
                color = when {
                    target == EditTarget.MISSING -> palette.error
                    promoted -> palette.primary
                    else -> palette.onSurfaceVariant
                })
        }
        Column(Modifier.panel()) {
            NodeField("名称", node.name, "选填", imported, KeyboardType.Text, enabled = editable) {
                change(node.copy(name = it))
            }
            PanelLine()
            NodeField("服务器地址", node.host, "域名或 IP", imported, KeyboardType.Uri, enabled = editable) {
                change(node.copy(host = it))
            }
            PanelLine()
            NodeField("端口", node.port, reviewing = imported, keyboard = KeyboardType.Number,
                invalid = !validPort && node.port.isNotEmpty(), enabled = editable) {
                change(node.copy(port = it))
            }
            PanelLine()
            NodeField("密码", node.password, "必填", imported, secret = true, enabled = editable) {
                change(node.copy(password = it))
            }
        }
        if (!validPort && node.port.isNotEmpty()) {
            Text("端口应为 1–65535", Modifier.padding(start = 12.dp, top = 6.dp), color = palette.error)
        }
        val certificateSummary = when {
            needsCa -> SELECT_CA
            node.pin.isNotBlank() -> "固定证书指纹"
            node.ca.isNotBlank() -> "自定义 CA 证书"
            else -> "系统默认"
        }
        val certInOverview = original == null || imported || needsCa
        val editCertificate = { focus.clearFocus(); openCertificate(true) }
        if (certInOverview) {
            Spacer(Modifier.height(14.dp))
            Column(Modifier.panel()) {
                MenuRow(null, "证书验证", certificateSummary, editable, onClick = editCertificate)
                PanelLine()
                MenuRow(null, if (expanded) "收起高级设置" else "高级设置", enabled = editable) {
                    expanded = !expanded
                }
            }
        } else {
            Row(Modifier.fillMaxWidth().padding(top = 14.dp)
                .clickable(enabled = editable) { expanded = !expanded }
                .padding(horizontal = 4.dp).heightIn(min = 48.dp),
                verticalAlignment = Alignment.CenterVertically) {
                Text("高级设置", fontSize = 19.sp, color = ink, fontWeight = FontWeight.Bold)
                Spacer(Modifier.width(4.dp))
                Box(Modifier.rotate(if (expanded) 180f else 0f)) { Glyph(Mark.Expand, ink, 22.dp) }
            }
        }
        if (expanded) {
            Spacer(Modifier.height(8.dp))
            NodeAdvancedFields(node, editable, change, if (certInOverview) null else certificateSummary, editCertificate)
        }
        if (canStart && original == null) {
            Row(Modifier.padding(start = 6.dp, top = 24.dp), verticalAlignment = Alignment.CenterVertically) {
                Glyph(Mark.Shield, palette.onSurfaceVariant, 24.dp)
                Spacer(Modifier.width(10.dp))
                Text("首次启动需要允许 VPN 连接", fontSize = 16.sp, color = palette.onSurfaceVariant)
            }
        }
        if (canStart) state.mode.startWarning?.let { warning ->
            Row(Modifier.padding(start = 6.dp, top = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                Glyph(Mark.Alert, warningInk, 24.dp)
                Spacer(Modifier.width(10.dp))
                Text(warning, fontSize = 16.sp, lineHeight = 22.sp, color = warningInk)
            }
        }
        Spacer(Modifier.height(if (original == null) 24.dp else 32.dp))
        ActionButton(when {
            saving -> "正在保存"
            canStart -> "保存并启动"
            active -> "保存并应用"
            original == null -> "保存为备用"
            else -> "保存修改"
        }, { submit(canStart) }, enabled = ready)
        if (canStart) {
            TextButton(onClick = { submit(false) }, enabled = ready,
                modifier = Modifier.fillMaxWidth().padding(top = 10.dp).heightIn(min = 48.dp)) {
                Text("仅保存", fontSize = 19.sp, fontWeight = FontWeight.Bold)
            }
        }
        if (original != null || imported && !active) {
            var showImport by remember { mutableStateOf(false) }
            TextButton(onClick = { showImport = !showImport }, enabled = editable,
                modifier = Modifier.fillMaxWidth().padding(top = 6.dp)) {
                Text(if (showImport) "收起导入选项" else "重新导入配置")
            }
            if (showImport) ImportButtons(Modifier, send, editable)
        }
    }
}

@Composable
private fun NodeAdvancedFields(node: Node, editable: Boolean, change: (Node) -> Unit,
                               certificateSummary: String?, editCertificate: () -> Unit) {
    var bandwidth by retain { mutableStateOf(false) }
    Column(Modifier.panel()) {
        NodeField("TLS 服务器名称", node.sni, "使用服务器地址", keyboard = KeyboardType.Uri, enabled = editable) {
            change(node.copy(sni = it))
        }
        if (certificateSummary != null) {
            PanelLine()
            MenuRow(null, "证书验证", certificateSummary, editable, onClick = editCertificate)
        }
        PanelLine()
        NodeField("混淆密码", node.obfs, "未设置", secret = true, enabled = editable) {
            change(node.copy(obfs = it))
        }
        PanelLine()
        val limit = if (node.up.isBlank() && node.down.isBlank()) "未设置" else "已设置"
        MenuRow(null, "带宽限制", limit, editable) { bandwidth = !bandwidth }
        if (bandwidth) {
            PanelLine()
            NodeField("上传带宽", node.up, "例如 10 Mbps", enabled = editable) { change(node.copy(up = it)) }
            PanelLine()
            NodeField("下载带宽", node.down, "例如 50 Mbps", enabled = editable) { change(node.copy(down = it)) }
        }
    }
}
