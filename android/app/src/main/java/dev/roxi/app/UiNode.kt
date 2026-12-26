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
internal fun ImportButtons(modifier: Modifier, send: (Cmd) -> Unit) {
    Row(modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(9.dp)) {
        for ((text, icon, action) in listOf(
            Triple("粘贴链接", Mark.Link, Cmd.ImportLink), Triple("导入 YAML", Mark.File, Cmd.ImportYaml)
        )) {
            FilledTonalButton(
                onClick = { send(action) }, modifier = Modifier.weight(1f).heightIn(min = 48.dp),
                colors = ButtonDefaults.filledTonalButtonColors(
                    containerColor = palette.primaryContainer, contentColor = palette.onPrimaryContainer),
                shape = fieldShape, contentPadding = PaddingValues(6.dp)
            ) {
                Glyph(icon, side = 18.dp)
                Spacer(Modifier.width(6.dp))
                Text(text, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

@Composable
private fun NodeField(
    label: String, input: String, modifier: Modifier = Modifier,
    keyboard: KeyboardType = KeyboardType.Ascii, secret: Boolean = false, invalid: Boolean = false,
    edit: (String) -> Unit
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
        value = input, onValueChange = edit, modifier = modifier.fillMaxWidth(),
        singleLine = true, isError = invalid, label = { Text(label, maxLines = 1) },
        shape = fieldShape, visualTransformation = if (secret && !revealed) PasswordVisualTransformation()
            else VisualTransformation.None,
        keyboardOptions = KeyboardOptions(
            keyboardType = if (secret) KeyboardType.Password else keyboard,
            imeAction = ImeAction.Next, autoCorrectEnabled = false
        ),
        trailingIcon = if (secret) ({
            Tool(if (revealed) Mark.Hidden else Mark.Eye, if (revealed) "隐藏" else "显示",
                tint = palette.onSurfaceVariant) { revealed = !revealed }
        }) else null
    )
}

@Composable
internal fun NodeEditor(
    state: UiState, node: Node, change: (Node) -> Unit, send: (Cmd) -> Unit, save: (Boolean) -> Unit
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
    val ready = !needsCa && node.host.isNotBlank() && node.password.isNotBlank() && validPort && !state.switching
    Column(Modifier.fillMaxSize()) {
        Column(
            Modifier.weight(1f).verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(11.dp)
        ) {
            ImportButtons(Modifier, send)
            if (needsCa) {
                Row(Modifier.panel().clickable { send(Cmd.ImportCa(node)) }.padding(start = 16.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    Text("请选择 CA 证书", Modifier.weight(1f), color = palette.primary)
                    Tool(Mark.File, "导入 CA 证书") { send(Cmd.ImportCa(node)) }
                }
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                NodeField("服务器地址", node.host, Modifier.weight(1f), KeyboardType.Uri) {
                    change(node.copy(host = it))
                }
                NodeField("端口", node.port, Modifier.width(100.dp), KeyboardType.Number,
                    invalid = !validPort && node.port.isNotEmpty()) { change(node.copy(port = it)) }
            }
            NodeField("密码", node.password, secret = true) { change(node.copy(password = it)) }
            NodeField("TLS 服务器名称 (SNI)", node.sni, keyboard = KeyboardType.Uri) {
                change(node.copy(sni = it))
            }
            NodeField("名称（选填）", node.name, keyboard = KeyboardType.Text) {
                change(node.copy(name = it))
            }
            Column(Modifier.panel()) {
                Row(Modifier.fillMaxWidth().clickable { expanded = !expanded }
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
                        NodeField("证书 SHA-256 指纹", node.pin) { change(node.copy(pin = it)) }
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Hint(if (node.ca.isBlank() || needsCa) "CA 证书" else "已导入 CA 证书",
                                Modifier.weight(1f).padding(start = 4.dp))
                            TextButton(onClick = { send(Cmd.ImportCa(node)) }) {
                                Text(if (node.ca.isBlank() || needsCa) "导入" else "更换")
                            }
                            if (node.ca.isNotEmpty()) {
                                Tool(Mark.Cross, "移除证书") { change(node.copy(ca = "")) }
                            }
                        }
                        NodeField("Salamander 混淆密码", node.obfs, secret = true) {
                            change(node.copy(obfs = it))
                        }
                        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            NodeField("上传带宽", node.up, Modifier.weight(1f)) { change(node.copy(up = it)) }
                            NodeField("下载带宽", node.down, Modifier.weight(1f)) { change(node.copy(down = it)) }
                        }
                    }
                }
            }
            Spacer(Modifier.height(12.dp))
        }
        Row(Modifier.fillMaxWidth().padding(16.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            if (state.status == Status.STOPPED) {
                OutlinedButton(
                    onClick = { focus.clearFocus(); save(false) }, enabled = ready,
                    modifier = Modifier.weight(1f).heightIn(min = 50.dp), shape = fieldShape
                ) { Text("仅保存") }
            }
            Button(
                onClick = { focus.clearFocus(); save(state.status == Status.STOPPED) },
                enabled = ready, modifier = Modifier.weight(1.5f).heightIn(min = 50.dp), shape = fieldShape
            ) {
                Text(if (state.status == Status.STOPPED) "保存并启动" else "保存", fontSize = 16.sp)
            }
        }
    }
}
