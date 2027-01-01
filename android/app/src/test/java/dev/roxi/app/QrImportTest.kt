package dev.roxi.app

import com.google.zxing.BarcodeFormat
import com.google.zxing.EncodeHintType
import com.google.zxing.qrcode.QRCodeWriter
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test
import java.nio.ByteBuffer

class QrImportTest {
    // A rotated QR in a landscape camera frame with row padding and a
    // non-zero buffer offset. The final row has no trailing padding.
    private fun scan(value: String): String {
        val side = 360
        val width = 480
        val stride = width + 16
        val offset = 7
        val code = QRCodeWriter().encode(value, BarcodeFormat.QR_CODE, side, side,
            mapOf(EncodeHintType.CHARACTER_SET to "UTF-8"))
        val y = ByteArray(offset + (side - 1) * stride + width) { -1 }
        for (row in 0 until side) for (col in 0 until side) {
            if (code[row, side - 1 - col]) y[offset + row * stride + (width - side) / 2 + col] = 0
        }
        val plane = ByteBuffer.wrap(y).asReadOnlyBuffer()
        plane.position(offset)
        val result = requireNotNull(decodeQr(plane, width, side, stride))
        assertEquals(offset, plane.position())
        return result
    }

    @Test fun importsBothSchemesThroughTheLinkParser() {
        for (scheme in listOf("hy2", "hysteria2")) {
            val value = "$scheme://demo%2Babc@node.example:8443?sni=tls.example#测试节点"
            val node = qrNode(scan(value))
            assertEquals(Profiles.link(value), node)
            assertEquals("测试节点", node.name)
            assertEquals("demo+abc", node.password)
        }
    }

    @Test fun rejectsOtherPayloadsAndUnsafeLinks() {
        for (value in listOf("https://node.example", "server: node.example", "hy2://node.example",
            "hy2://demo@node.example?insecure=1", "hysteria2://demo@node.example:0")) {
            val text = scan(value)
            assertThrows(UserError::class.java) { qrNode(text) }
        }
    }

    @Test fun skipsBlankAndIncompleteFrames() {
        val blank = ByteBuffer.allocate(320 * 240)
        assertNull(decodeQr(blank, 320, 240, 320))
        assertNull(decodeQr(blank, 320, 240, 336))
        assertNull(decodeQr(blank, 320, 240, 319))
    }
}
