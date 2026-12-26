package dev.roxi.app

import java.util.concurrent.Executor
import java.util.concurrent.Future
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.SynchronousQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit

// A cloud document provider may ignore interrupts. Bound both outstanding
// readers and their lifetimes, without occupying a tunnel thread.
internal class ImportWorker(
    private val cleanup:Executor,
    private val publish:(Result<Node>)->Unit,
    private val timeoutMs:Long=15000
) : AutoCloseable {
    private class Request(val abort:()->Unit){
        var reader:Future<*>?=null
        var timeout:Future<*>?=null
    }
    private val readers=ThreadPoolExecutor(0,2,30,TimeUnit.SECONDS,SynchronousQueue())
    private val timer=ScheduledThreadPoolExecutor(1).apply{removeOnCancelPolicy=true}
    private var pending:Request?=null

    @Synchronized fun submit(abort:()->Unit={},parse:()->Node) {
        cancel()
        val request=Request(abort)
        pending=request
        try {
            request.reader=readers.submit {
                val result=runCatching(parse)
                synchronized(this){
                    if(pending===request){
                        pending=null
                        request.timeout?.cancel(false)
                        publish(result)
                    }
                }
            }
            request.timeout=timer.schedule({
                synchronized(this){
                    if(pending===request){
                        cancel()
                        publish(Result.failure(UserError("导入超时，请重试")))
                    }
                }
            },timeoutMs,TimeUnit.MILLISECONDS)
        }catch(_:RejectedExecutionException){
            cancel()
            publish(Result.failure(UserError("导入忙，请稍后重试")))
        }
    }

    @Synchronized fun cancel(){
        val request=pending?:return
        pending=null
        request.timeout?.cancel(false)
        request.reader?.cancel(true)
        cleanup.execute { runCatching(request.abort) }
    }

    override fun close(){
        cancel()
        timer.shutdownNow()
        readers.shutdownNow()
    }
}
