package dev.roxi.app

import android.annotation.SuppressLint
import androidx.core.content.edit
import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.ComponentName
import android.content.Context
import java.io.File
import java.net.HttpURLConnection
import java.net.Proxy
import java.net.URL
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.util.concurrent.TimeUnit
import org.json.JSONObject

data class Snapshot(val folder:File,val title:String)

private val shaPattern=Regex("[a-f0-9]{40}")

internal class RuleSnapshots(private val dir:File,private val valid:(File)->Boolean) {
    @Synchronized fun load(saved:String,title:String,builtin:(Provider)->ByteArray):Snapshot {
        if(saved.matches(shaPattern) && valid(File(dir,saved)))return Snapshot(File(dir,saved),title)
        return Snapshot(install("builtin",builtin),"内置")
    }

    @Synchronized fun install(name:String,get:(Provider)->ByteArray):File {
        require(name=="builtin" || name.matches(shaPattern))
        val target=File(dir,name)
        if(valid(target))return target
        val temp=File(dir,"incoming-$name")
        temp.mkdirs()
        try{
            Policy.sources.forEach {s->
                val bytes=get(s)
                require(bytes.size in 8..8*1024*1024)
                File(temp,s.id+".mrs").outputStream().use { it.write(bytes);it.fd.sync() }
            }
            check(valid(temp))
            if(target.exists())check(target.deleteRecursively())
            check(temp.renameTo(target))
            return target
        }finally{if(temp.exists())temp.deleteRecursively()}
    }
}

class RuleFiles(private val app:Context,val home:File) {
    private val dir=File(home,"rules").apply{ mkdirs() }
    private val prefs=app.getSharedPreferences("rules",Context.MODE_PRIVATE)
    private val zone=ZoneId.of("Asia/Shanghai")
    private val repo="https://api.github.com/repos/MetaCubeX/meta-rules-dat"
    private val snapshots=RuleSnapshots(dir){it.isDirectory && Native.validateRules(it.absolutePath)}

    fun load():Snapshot {
        val saved=prefs.getString("active","").orEmpty()
        val title=prefs.getString("title",saved.take(8)).orEmpty()
        val current=snapshots.load(saved,title){s->app.assets.open("rules/"+s.id+".mrs").use{it.readBytes()}}
        if(saved.isNotEmpty() && current.folder.name=="builtin"){
            // Discard the old snapshot's daily check once. A failed retry still observes the cooldown.
            prefs.edit {remove("active");remove("title");remove("day");remove("attempt")}
        }
        return current
    }

    fun due(now:Instant=Instant.now()):Boolean {
        val local=now.atZone(zone).minusHours(6).minusMinutes(35)
        val day=local.toLocalDate().toString()
        return prefs.getString("day","")!=day && now.epochSecond-prefs.getLong("attempt",0)>=1800
    }

    fun fetch():Snapshot {
        prefs.edit {putLong("attempt",Instant.now().epochSecond)}
        val commit=JSONObject(String(download("$repo/branches/meta",false))).getJSONObject("commit")
        val hash=commit.getString("sha")
        require(hash.matches(shaPattern))
        val date=Instant.parse(commit.getJSONObject("commit").getJSONObject("committer").getString("date"))
            .atZone(zone).toLocalDate()
        val path=snapshots.install(hash){s->
            val file="geo/"+s.path+".mrs"
            runCatching {download("https://raw.githubusercontent.com/MetaCubeX/meta-rules-dat/$hash/$file",true)}
                .getOrElse{download("$repo/contents/$file?ref=$hash",true)}
        }
        return Snapshot(path,date.toString())
    }

    @SuppressLint("UseKtx") // The return value of commit() is needed for rollback.
    fun activate(current:Snapshot,previous:Snapshot){
        val date=LocalDate.parse(current.title)
        val day=Instant.now().atZone(zone).minusHours(6).minusMinutes(35).toLocalDate()
        val edit=prefs.edit().putString("active",current.folder.name).putString("title",current.title)
        if(!date.isBefore(day))edit.putString("day",day.toString())
        check(edit.commit())
        dir.listFiles()?.filter {it.name.matches(shaPattern)&&it!=current.folder&&it!=previous.folder}
            ?.forEach {it.deleteRecursively()}
    }

    private fun download(url:String,raw:Boolean):ByteArray{
        val c=URL(url).openConnection(Proxy.NO_PROXY) as HttpURLConnection
        try {
            c.setRequestProperty("User-Agent","Roxi-Android/0.5")
            c.setRequestProperty("Accept",if(raw)"application/vnd.github.raw+json" else "application/vnd.github+json")
            c.useCaches=false
            c.connectTimeout=6500
            c.readTimeout=12000
            c.instanceFollowRedirects=false
            check(c.responseCode==200)
            return c.inputStream.limited(if(raw)8*1024*1024 else 1024*1024)
        }finally{c.disconnect()}
    }
}

class RefreshJob:JobService(){
    companion object {
        fun schedule(app:Context){
            val service=app.getSystemService(JobScheduler::class.java)
            if(service.getPendingJob(535)==null){
                service.schedule(JobInfo.Builder(535,ComponentName(app,RefreshJob::class.java))
                    .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY).setPersisted(true)
                    .setPeriodic(TimeUnit.MINUTES.toMillis(45)).build())
            }
        }
    }
    @Volatile private var pending:JobParameters?=null
    override fun onStartJob(params:JobParameters):Boolean{
        pending=params
        (application as Roxi).refresh(false){
            if(pending===params){pending=null;jobFinished(params,false)}
        }
        return true
    }
    override fun onStopJob(params:JobParameters):Boolean{pending=null;return true}
}
