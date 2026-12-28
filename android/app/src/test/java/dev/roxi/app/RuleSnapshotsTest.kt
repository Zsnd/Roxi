package dev.roxi.app

import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class RuleSnapshotsTest {
    @get:Rule val temp=TemporaryFolder()
    private val hash="a".repeat(40)
    private fun data(source:Provider)="complete:${source.id}".toByteArray()
    private fun valid(dir:File)=Policy.sources.all {s->
        val file=File(dir,s.id+".mrs")
        file.isFile && file.readBytes().contentEquals(data(s))
    }

    @Test fun upgradeFallsBackThenRepairsTheSameRevisionAsAWhole(){
        val cache=RuleSnapshots(temp.root,::valid)
        val remote=temp.newFolder(hash)
        val builtin=temp.newFolder("builtin")
        for(dir in listOf(remote,builtin)) {
            Policy.sources.filter{it.id!="google"}.forEach {File(dir,it.id+".mrs").writeText("previous")}
        }
        val fallback=cache.load(hash,"2026-01-01",::data)
        assertEquals(builtin,fallback.folder)
        assertTrue(valid(builtin))
        assertThrows(IllegalStateException::class.java){
            cache.install(hash){if(it.id=="google")"broken mrs".toByteArray() else data(it)}
        }
        assertEquals("previous",File(remote,"cn-domain.mrs").readText())
        assertFalse(File(remote,"google.mrs").exists())
        assertEquals(fallback,cache.load(hash,"2026-01-01"){error("unexpected reinstall")})
        assertEquals(remote,cache.install(hash,::data))
        assertTrue(valid(remote))
        assertEquals(Snapshot(remote,"2026-01-01"),cache.load(hash,"2026-01-01"){error("unexpected fallback")})
    }

    @Test fun concurrentInstallersReuseOneCompleteSnapshot(){
        val cache=RuleSnapshots(temp.root,::valid)
        val pool=Executors.newFixedThreadPool(2)
        val ready=CountDownLatch(2)
        val reads=AtomicInteger()
        try {
            val results=List(2){
                pool.submit<File>{
                    ready.countDown()
                    check(ready.await(5,TimeUnit.SECONDS))
                    cache.install(hash){source->reads.incrementAndGet();data(source)}
                }
            }
            for(result in results)assertTrue(valid(result.get(10,TimeUnit.SECONDS)))
            assertEquals(8,reads.get())
        } finally {pool.shutdownNow()}
    }
}
