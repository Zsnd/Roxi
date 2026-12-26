package dev.roxi.app

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

class Vault(context:Context) {
    private val home=File(context.noBackupFilesDir, "vault").apply{mkdirs()}
    private val key:SecretKey by lazy {
        val alias="dev.roxi.private.1"
        val store=KeyStore.getInstance("AndroidKeyStore").apply{load(null)}
        store.getKey(alias,null) as? SecretKey ?: KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES,"AndroidKeyStore").run {
            init(KeyGenParameterSpec.Builder(alias,KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256).build())
            generateKey()
        }
    }
    @Synchronized fun read(name:String):String? {
        val file=AtomicFile(File(home,name))
        val data=try{file.readFully()}catch(e:java.io.FileNotFoundException){
            if(file.baseFile.exists())throw e
            return null
        }
        require(data.size>=28)
        val c=Cipher.getInstance("AES/GCM/NoPadding")
        c.init(Cipher.DECRYPT_MODE,key,GCMParameterSpec(128,data,0,12))
        c.updateAAD(name.toByteArray())
        return String(c.doFinal(data,12,data.size-12),Charsets.UTF_8)
    }
    @Synchronized fun isolateTraffic():Boolean {
        val source=File(home,"traffic")
        val target=File(home,"traffic.damaged-"+java.util.UUID.randomUUID())
        return source.isFile && source.renameTo(target)
    }
    @Synchronized fun write(name:String,value:String) {
        val file=AtomicFile(File(home,name))
        if(value.isEmpty()){ file.delete();return }
        val c=Cipher.getInstance("AES/GCM/NoPadding")
        c.init(Cipher.ENCRYPT_MODE,key)
        c.updateAAD(name.toByteArray())
        val encrypted=c.iv+c.doFinal(value.toByteArray())
        val stream=file.startWrite()
        try {
            stream.write(encrypted)
            stream.fd.sync()
            file.finishWrite(stream)
        } catch(e:Exception) {
            file.failWrite(stream)
            throw e
        }
        // AtomicFile may log a failed rename instead of throwing.
        check(file.readFully().contentEquals(encrypted))
    }
}
