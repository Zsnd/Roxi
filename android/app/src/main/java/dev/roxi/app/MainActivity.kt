package dev.roxi.app

import android.Manifest
import android.content.ClipboardManager
import android.content.ContentResolver
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.net.VpnService
import android.os.Bundle
import android.os.CancellationSignal
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.ViewModel
import java.io.InputStream
import java.util.concurrent.atomic.AtomicReference

private class Document(private val resolver:ContentResolver,private val uri:Uri) {
    private val signal=CancellationSignal()
    private val input=AtomicReference<InputStream?>()

    fun text():String {
        checkUser(uri.scheme=="content","请从文件选择器导入")
        return requireNotNull(resolver.openAssetFileDescriptor(uri,"r",signal)).use {file->
            file.createInputStream().use {stream->
                input.set(stream)
                try{
                    signal.throwIfCanceled()
                    String(stream.limited(131072)).removePrefix("\uFEFF")
                }finally{input.set(null)}
            }
        }
    }
    fun cancel(){
        try {signal.cancel()} finally {input.getAndSet(null)?.close()}
    }
}

class ImportState:ViewModel(){var draft:Node?=null}

class MainActivity:ComponentActivity(){
    private val app get()=application as Roxi
    private var openingScanner=false
    private val importer by viewModels<ImportState>()
    private val consent=registerForActivityResult(ActivityResultContracts.StartActivityForResult()){
        if(it.resultCode==RESULT_OK)app.permitted()
    }
    private val camera=registerForActivityResult(ActivityResultContracts.RequestPermission()){granted->
        if(isFinishing||isDestroyed)return@registerForActivityResult
        if(!granted){
            openingScanner=false
            app.error("扫码需要相机权限，可在系统设置中开启或改用粘贴链接")
        }else try{
            startActivity(Intent(this,ScanQrActivity::class.java))
        }catch(_:Exception){
            openingScanner=false
            app.error("无法打开扫码页面，请改用粘贴链接")
        }
    }
    private val yaml=registerForActivityResult(ActivityResultContracts.OpenDocument()){uri->
        if(uri!=null){
            val source=Document(application.contentResolver,uri)
            app.imports.submit(source::cancel){Profiles.yaml(source.text(),"HY2")}
        }
    }
    private val ca=registerForActivityResult(ActivityResultContracts.OpenDocument()){uri->
        val draft=importer.draft
        importer.draft=null
        if(draft!=null&&uri!=null){
            val source=Document(application.contentResolver,uri)
            app.imports.submit(source::cancel){
                val cert=source.text()
                Profiles.checkCert(cert)
                draft.copy(ca=cert)
            }
        }
    }
    private fun requestVpn(){
        if(isFinishing||isDestroyed)return
        try{
            val intent=VpnService.prepare(this)
            if(intent==null)app.permitted() else consent.launch(intent)
        }catch(_:Exception){app.error("无法申请 VPN 权限")}
    }
    private fun send(cmd:Cmd) {
        try {
            when(cmd){
                Cmd.ScanQr->if(!openingScanner && !isFinishing && !isDestroyed){
                    if(!packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)){
                        app.error("设备没有可用相机，请改用粘贴链接")
                    }else{
                        app.imports.cancel()
                        camera.launch(Manifest.permission.CAMERA)
                        openingScanner=true
                    }
                }
                Cmd.ImportYaml->{app.imports.cancel();yaml.launch(arrayOf("*/*"))}
                Cmd.ImportLink->{
                    val clip=getSystemService(ClipboardManager::class.java).primaryClip
                    val content=clip?.takeIf{it.itemCount>0}?.getItemAt(0)?.text.toString()
                    app.imports.submit{Profiles.link(content)}
                }
                is Cmd.ImportCa->{app.imports.cancel();importer.draft=cmd.node;ca.launch(arrayOf("*/*"))}
                Cmd.CancelImport->app.imports.cancel()
                else->app.send(cmd,::requestVpn)
            }
        }catch(_:Exception){app.error("无法读取，请重试")}
    }
    override fun onCreate(savedInstanceState:Bundle?){
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {RoxiApp(app.state.collectAsStateWithLifecycle().value,::send)}
    }
    override fun onResume(){super.onResume();openingScanner=false;app.resume()}
    override fun onPause(){app.visible=false;super.onPause()}
    override fun onDestroy(){
        if(isFinishing)app.imports.cancel()
        super.onDestroy()
    }
}
