package dev.roxi.app

import android.Manifest
import android.content.pm.PackageManager
import android.os.Bundle
import android.os.SystemClock
import android.util.Size
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.core.resolutionselector.ResolutionSelector
import androidx.camera.core.resolutionselector.ResolutionStrategy
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import java.util.concurrent.Executors

class ScanQrActivity : ComponentActivity() {
    private val app get() = application as Roxi
    private val worker = Executors.newSingleThreadExecutor()
    private var analysis: ImageAnalysis? = null
    private var nextFrame = 0L
    @Volatile private var session: Any? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        enableEdgeToEdge()
        if (checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            cameraFailed()
            return
        }
        val finder = PreviewView(this).apply {
            implementationMode = PreviewView.ImplementationMode.COMPATIBLE
            scaleType = PreviewView.ScaleType.FILL_CENTER
        }
        setContent { RoxiTheme { Scanner(finder, ::finish) } }
        try {
            val future = ProcessCameraProvider.getInstance(this)
            future.addListener({
                if (!isFinishing && !isDestroyed) {
                    try {
                        bindCamera(future.get(), finder)
                    } catch (_: Exception) {
                        cameraFailed()
                    }
                }
            }, mainExecutor)
        } catch (_: Exception) {
            cameraFailed()
        }
    }

    private fun bindCamera(provider: ProcessCameraProvider, finder: PreviewView) {
        val selector = when {
            provider.hasCamera(CameraSelector.DEFAULT_BACK_CAMERA) -> CameraSelector.DEFAULT_BACK_CAMERA
            provider.hasCamera(CameraSelector.DEFAULT_FRONT_CAMERA) -> CameraSelector.DEFAULT_FRONT_CAMERA
            else -> return cameraFailed()
        }
        val preview = Preview.Builder().build().also { it.setSurfaceProvider(finder.surfaceProvider) }
        val resolution = ResolutionSelector.Builder().setResolutionStrategy(
            ResolutionStrategy(Size(1280, 960), ResolutionStrategy.FALLBACK_RULE_CLOSEST_LOWER_THEN_HIGHER)
        ).build()
        val frames = ImageAnalysis.Builder().setResolutionSelector(resolution)
            .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST).build()
        analysis = frames
        frames.setAnalyzer(worker, ::analyze)
        // The lifecycle binding stops both use cases in the background and
        // unbinds them on destruction, without touching other camera clients.
        val camera = provider.bindToLifecycle(this, selector, preview, frames)
        camera.cameraInfo.cameraState.observe(this) { if (it.error != null) cameraFailed() }
    }

    private fun analyze(image: ImageProxy) {
        try {
            val active = session ?: return
            val now = SystemClock.elapsedRealtime()
            if (now < nextFrame) return
            nextFrame = now + 120
            val y = image.planes[0]
            val text = decodeQr(y.buffer, image.width, image.height, y.rowStride) ?: return
            mainExecutor.execute {
                if (session === active && !isFinishing && !isDestroyed) {
                    session = null
                    // Never put a credential-bearing link in an Intent or saved state.
                    app.imports.submit { qrNode(text) }
                    finish()
                }
            }
        } catch (_: Exception) {
            mainExecutor.execute { cameraFailed() }
        } finally {
            image.close()
        }
    }

    private fun cameraFailed() {
        if (isFinishing || isDestroyed) return
        app.error("相机不可用，请重试或改用粘贴链接")
        finish()
    }

    override fun onResume() {
        super.onResume()
        session = Any()
    }

    override fun onPause() {
        session = null
        super.onPause()
    }

    override fun onDestroy() {
        analysis?.clearAnalyzer()
        super.onDestroy()
        worker.shutdown()
    }
}

@Composable
private fun Scanner(finder: PreviewView, cancel: () -> Unit) {
    Surface(Modifier.fillMaxSize(), color = palette.background, contentColor = palette.onSurface) {
        Column(Modifier.windowInsetsPadding(WindowInsets.safeDrawing).padding(horizontal = 16.dp),
            horizontalAlignment = Alignment.CenterHorizontally) {
            Row(Modifier.fillMaxWidth().heightIn(min = 64.dp), verticalAlignment = Alignment.CenterVertically) {
                Title("扫描服务器二维码")
                TextButton(onClick = cancel) { Text("取消") }
            }
            Box(Modifier.weight(1f).widthIn(max = 520.dp).fillMaxWidth(), contentAlignment = Alignment.Center) {
                AndroidView(factory = { finder }, modifier = Modifier.aspectRatio(1f).clip(panelShape)
                    .background(Color.Black))
            }
            Text("请将 Hysteria 2 二维码完整放入框内", Modifier.padding(top = 16.dp),
                textAlign = TextAlign.Center)
            Text("仅在本机识别，确认后才会保存", Modifier.padding(top = 8.dp, bottom = 32.dp),
                color = palette.onSurfaceVariant, textAlign = TextAlign.Center)
        }
    }
}
