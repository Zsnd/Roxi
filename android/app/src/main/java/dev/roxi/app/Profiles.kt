package dev.roxi.app

import java.net.IDN
import java.net.Inet6Address
import java.net.InetAddress
import java.net.URI
import java.net.URLDecoder
import java.security.cert.CertificateFactory
import org.json.JSONObject
import org.json.JSONArray
import org.yaml.snakeyaml.LoaderOptions
import org.yaml.snakeyaml.Yaml
import org.yaml.snakeyaml.constructor.SafeConstructor

data class Profile(val node:Node?=null,val mode:Mode=Mode.RULE,val rules:List<Rule> = emptyList(),
                   val backups:List<Node> = emptyList(),val autoSwitch:Boolean=false)
class UserError(message:String):Exception(message)
internal fun checkUser(ok:Boolean,msg:String) { if(!ok) throw UserError(msg) }

object Profiles {
    private fun host(input:String):String {
        val value=input.trim().removeSurrounding("[","]").removeSuffix(".")
        checkUser(value.length in 1..253 && value.none{it.isWhitespace()||it in "/@?#%,"},"服务器地址无效")
        if(':' in value) {
            checkUser(value.matches(Regex("[a-fA-F0-9:.]+")) && InetAddress.getByName(value) is Inet6Address,"IPv6 地址无效")
            return value
        }
        if(value.all{it.isDigit()||it=='.'}) checkUser(ipv4(value),"IPv4 地址无效")
        return IDN.toASCII(value,IDN.USE_STD3_ASCII_RULES).lowercase()
    }

    fun ipv4(v:String) = v.split('.').let{parts -> parts.size==4 && parts.all {
        it.length in 1..3 && it.all { c -> c in '0'..'9'} && it.toInt()<=255 && (it=="0"||!it.startsWith("0"))
    }}

    fun validate(n:Node):Node {
        val h=host(n.host)
        checkUser(n.password.isNotBlank() && n.password.length<=4096,"请填写密码")
        checkUser(n.port.toIntOrNull() in 1..65535,"端口无效")
        val pin=n.pin.trim().replace(":","").lowercase()
        checkUser(pin.isEmpty() || pin.matches(Regex("[a-f0-9]{64}")),"请核对 SHA-256 指纹")
        if(n.ca.isNotBlank()) checkCert(n.ca)
        val sni=if(n.sni.isBlank()) "" else host(n.sni)
        for (limit in listOf(n.up,n.down)) checkUser(limit.isBlank()||limit.trim().matches(
            Regex("""[1-9][0-9]{0,8}(\.[0-9]+)?\s*([kKmMgGtT]?[bB](ps|/s)?)?""")),"带宽格式无效")
        return n.copy(host=h,name=n.name.trim().ifEmpty{h}.take(64),port=n.port.toInt().toString(),
            pin=pin,sni=sni,up=n.up.trim(),down=n.down.trim())
    }

    fun checkCert(value:String) {
        checkUser(value.length in 1..131072 && value.contains("BEGIN CERTIFICATE") && !value.contains("PRIVATE KEY") &&
            runCatching { CertificateFactory.getInstance("X.509").generateCertificates(value.byteInputStream()).isNotEmpty() }.getOrDefault(false),
            "请选择 PEM 格式的 CA 证书")
    }

    private fun unescape(s:String) = URLDecoder.decode(s.replace("+","%2B"),"UTF-8")
    private fun disabled(v:String?) = v.isNullOrBlank()||v.lowercase() in listOf("false","0","no")
    fun link(raw:String):Node {
        checkUser(raw.length<=16384,"链接过长")
        val u=URI(raw.trim())
        checkUser(u.scheme?.lowercase() in listOf("hy2","hysteria2") && u.host!=null,"请复制 HY2 链接")
        val q=u.rawQuery.orEmpty().split('&').filter{it.isNotEmpty()}.associate{
            unescape(it.substringBefore('=')).lowercase() to unescape(it.substringAfter('=',""))
        }
        val pin=q["pinsha256"].orEmpty()
        checkUser(disabled(q["insecure"])||pin.isNotEmpty(),"请提供证书指纹")
        val obfs=obfs(q["obfs"].orEmpty(),q["obfs-password"].orEmpty())
        return validate(Node(unescape(u.rawFragment.orEmpty()),u.host,
            if(u.port==-1)"443" else u.port.toString(),unescape(u.rawUserInfo.orEmpty()),
            q["sni"].orEmpty(),pin,obfs))
    }
    private fun obfs(kind:String,password:String):String {
        checkUser((kind.isEmpty() && password.isEmpty()) || (kind.lowercase()=="salamander" && password.isNotBlank()),"请核对 Salamander 混淆配置")
        return password
    }

    fun yaml(text:String,name:String,certificate:String=""):Node {
        val options=LoaderOptions().apply{
            maxAliasesForCollections=0
            isAllowDuplicateKeys=false
            nestingDepthLimit=12
            codePointLimit=131072
        }
        val root=Yaml(SafeConstructor(options)).load<Any>(text) as? Map<*,*> ?: throw UserError("YAML 格式无效")
        fun Map<*,*>.s(k:String)=this[k]?.toString().orEmpty()
        val server=root.s("server").trim()
        val multi=server.count { it==':' } > 1
        val hasPort=if(multi) server.contains("]:") else server.contains(":")
        val h=if(hasPort) server.substringBeforeLast(":") else server
        val port=if(hasPort) server.substringAfterLast(":") else "443"
        val tls=root["tls"] as? Map<*,*> ?: emptyMap<String,String>()
        checkUser(tls.s("key").isEmpty() && tls.s("cert").isEmpty(),"暂不支持双向 TLS")
        val pin=tls.s("pinSHA256")
        val ca=tls.s("ca")
        val pem=certificate.ifBlank { if(ca.startsWith("-----BEGIN CERTIFICATE")) ca else "" }
        // File refs are never resolved outside Android's selected documents.
        checkUser(disabled(tls.s("insecure"))||pin.isNotEmpty()||pem.isNotBlank()||ca.isNotBlank(),"请提供 CA 或证书指纹")
        val o=root["obfs"] as? Map<*,*>
        val bw=root["bandwidth"] as? Map<*,*>
        val n=validate(Node(name,h,port,root.s("auth"),tls.s("sni"),pin,
            obfs(o?.s("type").orEmpty(),(o?.get("salamander") as? Map<*,*>)?.s("password").orEmpty()),
            pem,bw?.s("up").orEmpty(),bw?.s("down").orEmpty()))
        if(ca.isNotBlank() && pem.isBlank() && pin.isEmpty()) return n.copy(ca="请选择 CA 证书")
        return n
    }

    private fun encodeNode(n:Node)=JSONObject().put("name",n.name).put("host",n.host)
            .put("port",n.port).put("password",n.password).put("sni",n.sni).put("pin",n.pin)
            .put("obfs",n.obfs).put("ca",n.ca).put("up",n.up).put("down",n.down)

    private fun decodeNode(it:JSONObject)=validate(Node(
        it.getString("name"),it.getString("host"),it.getString("port"),it.getString("password"),
        it.getString("sni"),it.getString("pin"),it.getString("obfs"),it.getString("ca"),
        it.getString("up"),it.getString("down")))

    fun encode(p:Profile):String {
        val json=JSONObject().put("mode",p.mode.name).put("autoSwitch",p.autoSwitch)
        p.node?.let{json.put("node",encodeNode(it))}
        json.put("backups",JSONArray(p.backups.map(::encodeNode)))
        val rules=JSONArray()
        p.rules.forEach {r->rules.put(JSONObject().put("value",r.value).put("proxy",r.proxy)
            .put("app",r.isApp).put("enabled",r.enabled))}
        return json.put("rules",rules).toString()
    }

    fun decode(raw:String):Profile {
        val j=JSONObject(raw)
        // 1.1.2 stored only "node". Keep it selected without rewriting the vault on startup.
        val n=if(j.has("node"))decodeNode(j.getJSONObject("node")) else null
        val b=if(j.has("backups"))j.getJSONArray("backups") else JSONArray()
        checkUser(b.length()<MAX_SERVERS,"服务器数量超出限制")
        val backups=List(b.length()){decodeNode(b.getJSONObject(it))}
        val autoSwitch=j.has("autoSwitch") && j.getBoolean("autoSwitch")
        val a=j.getJSONArray("rules")
        val list=List(a.length()){i->a.getJSONObject(i).let{Rule(it.getString("value"),it.getBoolean("proxy"),it.getBoolean("app"),it.getBoolean("enabled"))}}
        return Profile(n,Mode.valueOf(j.getString("mode")),list,backups,autoSwitch).checkedServers()
    }
}
