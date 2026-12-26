package dev.roxi.app

import android.app.Application
import org.json.JSONObject
import java.io.File

// Optional, one-time private USB provisioning. No intent or exported component.
internal fun bootstrap(app:Application,vault:Vault) {
    val file=File(app.applicationInfo.dataDir,"roxi-once")
    if(!file.isFile)return
    try{
        if(vault.read("profile")!=null)return
        val source=JSONObject(String(file.inputStream().limited(400000)))
        val node=Profiles.yaml(source.getString("yaml"),"Roxi HY2",source.getString("ca"))
        val checked=Profiles.validate(node.copy(sni=node.host))
        vault.write("profile",Profiles.encode(Profile(node=checked)))
    }finally{file.delete()}
}
