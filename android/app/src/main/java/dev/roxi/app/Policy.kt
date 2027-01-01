package dev.roxi.app

import java.io.File
import java.net.Inet6Address
import java.net.InetAddress
import org.json.JSONArray
import org.json.JSONObject

data class Provider(val id:String,val path:String,val proxy:Boolean,val title:String)

object Policy {
    const val TUN_MTU=1500
    val sources = listOf(
        Provider("google","geosite/google",true,"Google"),
        Provider("cn-domain","geosite/cn",false,"国内域名"),
        Provider("microsoft-cn","geosite/microsoft@cn",false,"微软国内服务"),
        Provider("apple-cn","geosite/apple-cn",false,"苹果国内服务"),
        Provider("gfw","geosite/gfw",true,"GFWList"),
        Provider("openai","geosite/openai",true,"OpenAI"),
        Provider("github","geosite/github",true,"GitHub"),
        Provider("cn-ip","geoip/cn",false,"国内 IP")
    )
    private val lan=listOf("localhost","lan","local","home.arpa")
    private val nets=listOf("0.0.0.0/8","10.0.0.0/8","100.64.0.0/10","127.0.0.0/8","169.254.0.0/16",
        "172.16.0.0/12","192.168.0.0/16","224.0.0.0/4","255.255.255.255/32","::/128","::1/128",
        "fe80::/10","fc00::/7","ff00::/8")
    private data class Entry(val order:Int, val specificity:Int,val expr:String,val action:String)
    private fun ip(v:String) = if(':' in v) "IP-CIDR6,$v" else "IP-CIDR,$v"
    private fun entry(r:Rule):Entry {
        val raw=r.value.trim()
        val x=raw.lowercase()
        checkUser(x.length in 1..253 && x.none{it.isWhitespace()||it in ",()"},"规则格式无效")
        val dest=if(r.proxy)"HY2" else "DIRECT"
        if(r.isApp) {
            checkUser(raw.matches(Regex("[A-Za-z][A-Za-z0-9_]*(\\.[A-Za-z0-9_]+)*")) && raw!="dev.roxi.app","应用包名无效")
            return Entry(4,0,"PROCESS-NAME,$raw",dest)
        }
        val addr=x.substringBefore('/')
        if(':' in addr || '/' in x || addr.all{it.isDigit() || it=='.'}) {
            val v6=':' in addr
            if(v6) checkUser(addr.matches(Regex("[0-9a-f:.]+"))&&InetAddress.getByName(addr) is Inet6Address,"IPv6 地址无效")
            else checkUser(Profiles.ipv4(addr),"IPv4 地址无效")
            val bits=if(v6)128 else 32
            val prefix=if('/' in x)x.substringAfter('/').toIntOrNull() ?: -1 else bits
            checkUser(prefix in 0..bits,"IP 前缀长度无效")
            return Entry(3,prefix,ip("$addr/$prefix"),"$dest,no-resolve")
        }
        val suffix=x.startsWith("+.")||x.startsWith('.')
        val domain=x.removePrefix("+.").removePrefix(".").removeSuffix(".")
        checkUser(domain.split('.').all{it.length in 1..63 && it.matches(Regex("[a-z0-9_?*-]+")) && !it.startsWith('-') && !it.endsWith('-')}
            && domain.any{it.isLetterOrDigit()},"请核对域名或通配符")
        val wildcard=domain.any{it=='*'||it=='?'}
        checkUser(!suffix||!wildcard,"请使用一种匹配方式")
        return when {
            suffix -> Entry(2,domain.length,"DOMAIN-SUFFIX,$domain",dest)
            wildcard -> Entry(1,domain.count{it!='*'&&it!='?'},"DOMAIN-WILDCARD,$domain",dest)
            else -> Entry(0,0,"DOMAIN,$domain",dest)
        }
    }

    fun lines(mode:Mode,rules:List<Rule>):List<String> = buildList {
        lan.forEach{add("DOMAIN-SUFFIX,$it,DIRECT")}
        nets.forEach{add(ip(it)+",DIRECT,no-resolve")}
        if(mode==Mode.RULE){
            checkUser(rules.size<=2048,"手动规则过多")
            val entries=rules.filter{it.enabled}.map(::entry)
            checkUser(entries.distinctBy{it.expr}.size==entries.size,"已存在相同规则")
            entries.sortedWith(compareBy<Entry>{it.order}.thenByDescending{it.specificity}).forEach{add(it.expr+","+it.action)}
            sources.forEach{add("RULE-SET,"+it.id+","+(if(it.proxy)"HY2" else "DIRECT")+(if(it.id=="cn-ip")",no-resolve" else ""))}
        }
        add(if(mode==Mode.DIRECT)"MATCH,DIRECT" else "MATCH,HY2")
    }

    fun physicalDns(systemDns:List<String>)=systemDns.filter{
        it.isNotBlank() && '%' !in it && it!="198.18.0.2" && !it.startsWith("fdfe:dcba:9876:")
    }.distinct().ifEmpty{listOf("223.5.5.5","119.29.29.29")}

    fun routing(profile:Profile,dir:File):JSONObject {
        val providers=JSONObject()
        if(profile.mode==Mode.RULE) sources.forEach { s->
            providers.put(s.id,JSONObject().put("type","file").put("format","mrs").put("behavior",if(s.id=="cn-ip")"ipcidr" else "domain")
                .put("path",File(dir,s.id+".mrs").absolutePath))
        }
        return JSONObject().put("rule-providers",providers).put("rules",JSONArray(lines(profile.mode,profile.rules)))
    }

    private fun outbound(n:Node):JSONObject {
        val outbound=JSONObject().put("type","hysteria2").put("name","HY2").put("server",n.host)
            .put("port",n.port.toInt()).put("udp",true).put("skip-cert-verify",false).put("password",n.password)
        if(n.sni.isNotEmpty()) outbound.put("sni",n.sni)
        if(n.obfs.isNotEmpty()) outbound.put("obfs","salamander").put("obfs-password",n.obfs)
        if(n.pin.isNotEmpty()) outbound.put("fingerprint",n.pin)
        if(n.up.isNotEmpty()) outbound.put("up",n.up)
        if(n.down.isNotEmpty()) outbound.put("down",n.down)
        return outbound
    }

    internal fun backupProbe(node:Node,id:Long,token:String):String {
        val n=Profiles.validate(node)
        return outbound(n).put("id",id).put("token",token)
            .put("ca",if(n.pin.isEmpty())n.ca else "").toString()
    }

    fun config(profile:Profile,dir:File,port:Int,token:String,systemDns:List<String>,directIpv4Only:Boolean=false):JSONObject {
        val n=Profiles.validate(requireNotNull(profile.node))
        val outbound=outbound(n)
        val physical=JSONArray(physicalDns(systemDns).map{if(':' in it)"[$it]:53" else it})
        val local=JSONObject()
        lan.forEach{local.put("+.$it",physical)}
        val nameservers=if(profile.mode==Mode.DIRECT)physical else JSONArray().put("https://1.1.1.1/dns-query#HY2")
        val dns=JSONObject().put("enable",true).put("ipv6",true).put("enhanced-mode","fake-ip")
            .put("fake-ip-range","198.18.0.1/16").put("fake-ip-range6","fdfe:dcba:9876::1/64")
            .put("fake-ip-filter",JSONArray(lan.map{"+.$it"})).put("nameserver",nameservers)
            .put("default-nameserver",physical).put("direct-nameserver",physical).put("proxy-server-nameserver",physical)
            .put("nameserver-policy",local).put("use-hosts",true)
        val tun=JSONObject().put("enable",true).put("stack","gvisor").put("auto-route",false)
            .put("auto-detect-interface",false).put("strict-route",false).put("mtu",TUN_MTU)
            .put("inet6-address",JSONArray().put("fdfe:dcba:9876::1/126"))
            .put("dns-hijack",JSONArray().put("any:53").put("tcp://any:53"))
        val cfg=routing(profile,dir).put("mode","rule").put("log-level","silent").put("ipv6",true).put("allow-lan",false)
            .put("roxi-direct-ipv4-only",directIpv4Only)
            .put("external-controller","127.0.0.1:$port").put("secret",token).put("find-process-mode","always")
            .put("geo-auto-update",false).put("dns",dns).put("tun",tun).put("proxies",JSONArray().put(outbound))
            .put("profile",JSONObject().put("store-selected",false).put("store-fake-ip",false))
        if(n.pin.isBlank() && n.ca.isNotEmpty()) cfg.put("tls",JSONObject().put("custom-certifactes",JSONArray().put(n.ca)))
        return cfg
    }
}
