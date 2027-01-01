package dev.roxi.app

import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.LocalActivity
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.retain.retain
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable
internal fun ImportButtons(modifier: Modifier, send: (Cmd) -> Unit, enabled: Boolean = true) {
    Row(modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        for ((text, icon, action) in listOf(
            Triple("扫码", Mark.Scan, Cmd.ScanQr), Triple("粘贴", Mark.Link, Cmd.ImportLink),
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
    label: String, input: String, modifier: Modifier = Modifier,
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
    OutlinedTextField(
        value = input, onValueChange = edit, enabled = enabled, modifier = modifier.fillMaxWidth(),
        singleLine = true, isError = invalid, label = { Text(label, maxLines = 1) },
        shape = fieldShape, visualTransformation = if (secret && !revealed) PasswordVisualTransformation()
            else VisualTransformation.None,
        keyboardOptions = KeyboardOptions(
            keyboardType = if (secret) KeyboardType.Password else keyboard,
            imeAction = ImeAction.Next, autoCorrectEnabled = false
        ),
        trailingIcon = if (secret) ({
            Tool(if (revealed) Mark.Hidden else Mark.Eye, if (revealed) "隐藏" else "显示",
                enabled = enabled, tint = palette.onSurfaceVariant) { revealed = !revealed }
        }) else null
    )
}

@Composable
internal fun NodeEditor(
    state: UiState, node: Node, original: Node?, imported: Boolean, saving: Boolean, target: EditTarget,
    change: (Node) -> Unit, send: (Cmd) -> Unit, save: (Boolean) -> Unit
) {
    val window = LocalActivity.current?.window
    DisposableEffect(window) {
        val flag = WindowManager.LayoutParams.FLAG_SECURE
        val owned = window != null && (window.attributes.flags and flag) == 0
        if (owned) window?.addFlags(flag)
        onDispose { if (owned) window?.clearFlags(flag) }
    }
    val focus = LocalFocusManager.current
    var expanded by retain { mutableStateOf(false) }
    val validPort = (node.port.toIntOrNull() ?: 0) in 1..65535
    val needsCa = node.ca == "请选择 CA 证书"
    val editable = !saving && target != EditTarget.MISSING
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
    Column(Modifier.fillMaxSize()) {
        Column(
            Modifier.weight(1f).verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(11.dp)
        ) {
            ImportButtons(Modifier, send, editable)
            if (target == EditTarget.MISSING && !saving) {
                Text("服务器列表已变化，请返回重新选择。", color = palette.error)
            } else if (promoted) {
                Text("正在编辑的服务器已切换为当前服务器。保存时将再次确认。", color = palette.primary, fontSize = 14.sp)
            } else if (target == EditTarget.BACKUP && original != null) {
                Text("正在编辑备用服务器，保存后不影响当前连接。", color = palette.onSurfaceVariant, fontSize = 14.sp)
            } else if (!active && original == null) {
                Text("新服务器将保存为备用，当前服务器保持不变。", color = palette.onSurfaceVariant, fontSize = 14.sp)
            }
            if (needsCa) {
                Row(Modifier.panel().clickable(enabled = editable) { send(Cmd.ImportCa(node)) }.padding(start = 16.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    Text("请选择 CA 证书", Modifier.weight(1f), color = palette.primary)
                    Tool(Mark.File, "导入 CA 证书", editable) { send(Cmd.ImportCa(node)) }
                }
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                NodeField("服务器地址", node.host, Modifier.weight(1f), KeyboardType.Uri, enabled = editable) {
                    change(node.copy(host = it))
                }
                NodeField("端口", node.port, Modifier.width(100.dp), KeyboardType.Number,
                    invalid = !validPort && node.port.isNotEmpty(), enabled = editable) { change(node.copy(port = it)) }
            }
            NodeField("密码", node.password, secret = true, enabled = editable) { change(node.copy(password = it)) }
            NodeField("TLS 服务器名称 (SNI)", node.sni, keyboard = KeyboardType.Uri, enabled = editable) {
                change(node.copy(sni = it))
            }
            NodeField("名称（选填）", node.name, keyboard = KeyboardType.Text, enabled = editable) {
                change(node.copy(name = it))
            }
            Column(Modifier.panel()) {
                Row(Modifier.fillMaxWidth().clickable(enabled = editable) { expanded = !expanded }
                    .padding(horizontal = 16.dp).heightIn(min = 54.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    Text("高级设置", Modifier.weight(1f), fontWeight = FontWeight.Medium)
                    if (!expanded) {
                        if (node.pin.isNotEmpty()) Hint("SHA-256")
                        else if (node.ca.isNotEmpty() && !needsCa) Hint("CA")
                        Spacer(Modifier.width(8.dp))
                    }
                    Glyph(if (expanded) Mark.Expand else Mark.Next, palette.onSurfaceVariant, 18.dp)
                }
                if (expanded) {
                    Column(Modifier.padding(horizontal = 12.dp).padding(bottom = 14.dp),
                        verticalArrangement = Arrangement.spacedBy(9.dp)) {
                        NodeField("证书 SHA-256 指纹", node.pin, enabled = editable) { change(node.copy(pin = it)) }
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Hint(if (node.ca.isBlank() || needsCa) "CA 证书" else "已导入 CA 证书",
                                Modifier.weight(1f).padding(start = 4.dp))
                            TextButton(onClick = { send(Cmd.ImportCa(node)) }, enabled = editable) {
                                Text(if (node.ca.isBlank() || needsCa) "导入" else "更换")
                            }
                            if (node.ca.isNotEmpty()) {
                                Tool(Mark.Cross, "移除证书", editable) { change(node.copy(ca = "")) }
                            }
                        }
                        NodeField("Salamander 混淆密码", node.obfs, secret = true, enabled = editable) {
                            change(node.copy(obfs = it))
                        }
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            NodeField("上传带宽", node.up, Modifier.weight(1f), enabled = editable) { change(node.copy(up = it)) }
                            NodeField("下载带宽", node.down, Modifier.weight(1f), enabled = editable) { change(node.copy(down = it)) }
                        }
                    }
                }
            }
            Spacer(Modifier.height(12.dp))
        }
        Row(Modifier.fillMaxWidth().padding(16.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            if (canStart) {
                OutlinedButton(
                    onClick = { submit(false) }, enabled = ready,
                    modifier = Modifier.weight(1f).heightIn(min = 50.dp), shape = fieldShape
                ) { Text("仅保存") }
            }
            Button(
                onClick = { submit(canStart) },
                enabled = ready, modifier = Modifier.weight(1.5f).heightIn(min = 50.dp), shape = fieldShape
            ) {
                Text(when {
                    saving -> "正在保存"
                    canStart -> "保存并启动"
                    active -> "保存并应用"
                    original == null -> "保存为备用"
                    else -> "保存修改"
                }, fontSize = 16.sp)
            }
        }
    }
}
