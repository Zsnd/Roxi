package dev.roxi.app

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.retain.retain
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

internal const val SELECT_CA = "请选择 CA 证书"

private enum class Verification(val title: String) {
    SYSTEM("系统默认"), CA("自定义 CA 证书"), PIN("固定证书指纹")
}

// Keep the choice local until Save. Back must leave the original certificate intact.
@Composable
internal fun CertificatePage(node: Node, importedCa: String?, editable: Boolean, reading: Boolean,
                             importCa: () -> Unit, save: (Node) -> Unit) {
    var verification by retain { mutableStateOf(when {
        node.pin.isNotBlank() -> Verification.PIN
        node.ca.isNotBlank() -> Verification.CA
        else -> Verification.SYSTEM
    }) }
    var pin by retain { mutableStateOf(node.pin) }
    val ca = importedCa ?: node.ca
    val haveCa = ca.isNotBlank() && ca != SELECT_CA
    val fingerprint = pin.trim().replace(":", "")
    val validPin = fingerprint.length == 64 && fingerprint.all { it in "0123456789abcdefABCDEF" }
    val ready = editable && !reading && when (verification) {
        Verification.SYSTEM -> true
        Verification.CA -> haveCa
        Verification.PIN -> validPin
    }

    Column(Modifier.fillMaxSize().padding(horizontal = 16.dp).padding(bottom = 24.dp)) {
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(top = 20.dp, bottom = 24.dp)) {
            Column(Modifier.panel().selectableGroup()) {
                Verification.entries.forEachIndexed { index, choice ->
                    if (index > 0) PanelLine()
                    val selected = choice == verification
                    Row(Modifier.fillMaxWidth().selectable(selected, editable && !reading, Role.RadioButton) {
                        verification = choice
                    }.heightIn(min = 68.dp).padding(horizontal = 22.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically) {
                        Text(choice.title, Modifier.weight(1f), fontSize = 19.sp, fontWeight = FontWeight.SemiBold)
                        RadioButton(selected, onClick = null, enabled = editable && !reading)
                    }
                }
            }
            when (verification) {
                Verification.CA -> {
                    SectionHeading("CA 证书", Modifier.padding(start = 8.dp, top = 30.dp, bottom = 10.dp))
                    Row(Modifier.panel().clickable(enabled = editable && !reading, onClick = importCa)
                        .heightIn(min = 74.dp).padding(horizontal = 20.dp, vertical = 12.dp),
                        verticalAlignment = Alignment.CenterVertically) {
                        Glyph(Mark.File, ink, 32.dp)
                        Spacer(Modifier.width(16.dp))
                        Text(when {
                            reading -> "正在验证 CA 证书…"
                            haveCa -> "已导入 CA 证书"
                            else -> SELECT_CA
                        }, Modifier.weight(1f),
                            fontWeight = FontWeight.SemiBold, fontSize = 17.sp)
                        if (reading) CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp)
                        else Text(if (haveCa) "更换" else "选择", color = palette.primary,
                            fontSize = 18.sp, fontWeight = FontWeight.Bold)
                    }
                    CertificateNote("请确认文件来自可信来源")
                }
                Verification.PIN -> {
                    SectionHeading("SHA-256 指纹", Modifier.padding(start = 8.dp, top = 30.dp, bottom = 10.dp))
                    OutlinedTextField(pin, { pin = it }, Modifier.fillMaxWidth(), enabled = editable && !reading,
                        placeholder = { Text("输入证书的 SHA-256 指纹") }, minLines = 3, maxLines = 5,
                        shape = fieldShape, isError = pin.isNotBlank() && !validPin,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Ascii, autoCorrectEnabled = false))
                    CertificateNote("请核对 64 位十六进制指纹，允许用冒号分隔。")
                }
                Verification.SYSTEM -> if (node.pin.isNotBlank() || node.ca.isNotBlank()) {
                    CertificateNote("保存后将移除自定义 CA 证书和固定指纹。")
                }
            }
            if (!editable) Text("服务器列表已变化，请返回重新选择。", color = palette.error)
        }
        ActionButton("保存", {
            save(when (verification) {
                Verification.SYSTEM -> node.copy(ca = "", pin = "")
                Verification.CA -> node.copy(ca = ca, pin = "")
                // Older profiles may contain both. Keep their inactive CA when editing the pin.
                Verification.PIN -> node.copy(pin = fingerprint,
                    ca = if (node.pin.isNotBlank() && node.ca != SELECT_CA) node.ca else "")
            })
        }, enabled = ready)
    }
}

@Composable
private fun CertificateNote(message: String) {
    Row(Modifier.padding(start = 8.dp, top = 18.dp), verticalAlignment = Alignment.CenterVertically) {
        Glyph(Mark.Shield, palette.onSurfaceVariant, 24.dp)
        Spacer(Modifier.width(12.dp))
        Text(message, color = palette.onSurfaceVariant, fontSize = 16.sp)
    }
}
