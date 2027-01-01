package dev.roxi.app

import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import java.nio.ByteBuffer

internal fun qrNode(text: String): Node {
    val link = text.trim()
    checkUser(link.startsWith("hy2://", true) || link.startsWith("hysteria2://", true),
        "请扫描 Hysteria 2 服务器二维码")
    return Profiles.link(link)
}

// CameraX's YUV_420_888 luma plane has one byte per pixel. Copy only the
// square shown in the viewfinder, ignoring row padding and the U/V planes.
// ZXing uses the QR finder patterns to handle sensor rotation.
internal fun decodeQr(luma: ByteBuffer, width: Int, height: Int, rowStride: Int): String? {
    val side = minOf(width, height)
    if (side <= 0 || rowStride < width || (height - 1L) * rowStride + width > luma.remaining()) return null
    val plane = luma.duplicate()
    val first = plane.position() + (height - side) / 2 * rowStride + (width - side) / 2
    val pixels = ByteArray(side * side)
    for (row in 0 until side) {
        plane.position(first + row * rowStride)
        plane.get(pixels, row * side, side)
    }
    val source = PlanarYUVLuminanceSource(pixels, side, side, 0, 0, side, side, false)
    return try {
        QRCodeReader().decode(BinaryBitmap(HybridBinarizer(source)),
            mapOf(DecodeHintType.CHARACTER_SET to "UTF-8")).text
    } catch (_: ReaderException) {
        null // No complete code in this frame.
    }
}
