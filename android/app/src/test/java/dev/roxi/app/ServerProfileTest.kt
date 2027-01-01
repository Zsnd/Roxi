package dev.roxi.app

import java.io.File
import java.io.IOException
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test

class ServerProfileTest {
    private val a=Node("Alpha","alpha.example",password="test-a")
    private val b=Node("Beta","beta.example",password="test-b")
    private val c=Node("Gamma","gamma.example",password="test-c")
    private val profile=Profile(a,Mode.GLOBAL,listOf(Rule("sample.example",true)),listOf(b,c))
    private val running=UiState(status=Status.RUNNING,node=a,backups=listOf(b,c),mode=Mode.GLOBAL)

    @Test fun legacyProfileKeepsSelectionAndRulesWithoutEnablingFailover(){
        val legacy="""{"mode":"GLOBAL","node":{"name":"Alpha","host":"alpha.example","port":"443",
            "password":"test-a","sni":"","pin":"","obfs":"","ca":"","up":"","down":""},
            "rules":[{"value":"sample.example","proxy":true,"app":false,"enabled":true}]}"""
        val old=Profiles.decode(legacy)
        assertEquals(profile.copy(backups=emptyList()),old)
        assertFalse(old.autoSwitch)
        assertEquals(Profile(),Profiles.decode("""{"mode":"RULE","rules":[]}"""))
        val saved=profile.copy(autoSwitch=true)
        assertEquals(saved,Profiles.decode(Profiles.encode(saved)))
    }

    @Test fun importsUseTheFirstServerThenAddBackupsUnlessEditingExplicitly(){
        val initial=Profile().changeServer(Cmd.Save(a,null,true,0),UiState())
        assertEquals(a,initial.node)
        val link=Profiles.link("hy2://test-b@beta.example#Beta")
        val yaml=Profiles.yaml("server: gamma.example:443\nauth: test-c","Gamma")
        val withBackup=initial.changeServer(Cmd.Save(link,null,false,0),running)
        assertEquals(initial.copy(backups=listOf(b)),withBackup)
        val edited=withBackup.changeServer(Cmd.Save(yaml,b,false,0),running)
        assertEquals(initial.copy(backups=listOf(c)),edited)
        assertEquals(ProfileUpdate.STORAGE,withBackup.updateFor(edited))
        assertEquals(ProfileUpdate.RELOAD,edited.updateFor(edited.changeServer(Cmd.Save(b,a,false,0),running)))
        assertThrows(UserError::class.java){
            initial.changeServer(Cmd.Save(link,null,true,0),UiState(node=a))
        }
    }

    @Test fun duplicateChecksIgnoreNamesAfterNormalizationAndAllowDistinctCredentials(){
        for (duplicate in listOf(a.copy(name="Other",host="ALPHA.EXAMPLE."),c.copy(name="Other"))){
            assertThrows(UserError::class.java){profile.changeServer(Cmd.Save(duplicate,null,false,0),running)}
            assertThrows(UserError::class.java){profile.changeServer(Cmd.Save(duplicate,b,false,0),running)}
        }
        val added=profile.changeServer(Cmd.Save(a.copy(password="different"),null,false,0),running)
        assertEquals(3,added.backups.size)
        assertThrows(UserError::class.java){Profiles.decode(Profiles.encode(profile.copy(backups=listOf(a))))}
    }

    @Test fun limitCountsSelectedServerButAllowsEditingAtCapacity(){
        val full=profile.copy(backups=List(31){b.copy(host="backup-$it.example")})
        assertEquals(full,Profiles.decode(Profiles.encode(full)))
        assertThrows(UserError::class.java){full.changeServer(Cmd.Save(c,null,false,0),running)}
        assertThrows(UserError::class.java){Profiles.decode(Profiles.encode(full.copy(backups=full.backups+c)))}
        assertEquals(c,full.changeServer(Cmd.Save(c,full.backups.last(),false,0),running).backups.last())
        val orphan=JSONObject(Profiles.encode(profile)).apply{remove("node")}
        assertThrows(UserError::class.java){Profiles.decode(orphan.toString())}
    }

    @Test fun equivalentIpv6HostsAndSniCannotBypassDuplicateChecks(){
        val literal="2001:0DB8:0000:0000:0000:0000:0000:0001"
        val short="2001:db8::1"
        for (original in listOf(a.copy(host=literal),a.copy(sni=literal))){
            val saved=Profile(Profiles.validate(original))
            assertEquals(original,Profiles.decode(Profiles.encode(saved)).node)
            val alternate=original.copy(host=original.host.replace(literal,short),
                sni=original.sni.replace(literal,short),name="Alias")
            assertThrows(UserError::class.java){saved.changeServer(Cmd.Save(alternate,null,false,0),running)}
        }
    }

    @Test fun confirmationsDisambiguateIdenticallyNamedServersWithoutSecrets(){
        val first=a.copy(name="HY2")
        val second=b.copy(name="HY2",host="2001:db8::1",port="8443")
        assertEquals("HY2 · alpha.example:443",first.confirmationLabel)
        assertEquals("HY2 · [2001:db8::1]:8443",second.confirmationLabel)
        assertEquals("[2001:db8::1]:8443",second.copy(name="").confirmationLabel)
        assertFalse(second.confirmationLabel.contains(second.password))
    }

    @Test fun draftsFollowTheirServerAfterFailoverWithoutRelaxingTheCoreRevisionCheck(){
        val changed=profile.changeServer(Cmd.SelectServer(b,0),running)
        val state=running.copy(node=changed.node,backups=changed.backups,serverRevision=1)
        assertEquals(EditTarget.BACKUP,state.editTarget(a,wasCurrent=true))
        assertEquals(EditTarget.PROMOTED,state.editTarget(b,wasCurrent=false))
        assertEquals(EditTarget.CURRENT,state.editTarget(b,wasCurrent=true))
        assertEquals(EditTarget.BACKUP,state.editTarget(null,wasCurrent=false))
        assertEquals(EditTarget.MISSING,state.editTarget(c.copy(name="old"),wasCurrent=false))
        val edit=a.copy(password="new")
        assertThrows(UserError::class.java){changed.changeServer(Cmd.Save(edit,a,false,0),state)}
        val corrected=changed.changeServer(Cmd.Save(edit,a,false,state.serverRevision),state)
        assertEquals(changed.copy(backups=listOf(edit,c)),corrected)
        val scan=Profiles.link("hy2://sample@delta.example#Delta")
        val added=changed.changeServer(Cmd.Save(scan,null,false,state.serverRevision),state)
        assertEquals(changed.copy(backups=listOf(a,c,scan)),added)
    }

    @Test fun switchingSwapsSlotsAndRejectsStaleOrBusyEdits(){
        val selected=profile.changeServer(Cmd.SelectServer(c,0),running)
        assertEquals(profile.copy(node=c,backups=listOf(b,a)),selected)
        assertEquals(profile,selected.changeServer(Cmd.SelectServer(a,1),running.copy(serverRevision=1)))
        for(cmd in listOf(Cmd.Save(a.copy(name="new"),a,false,0),Cmd.DeleteServer(b,0),
            Cmd.SelectServer(b,0),Cmd.AutoSwitch(true,0))){
            assertThrows(UserError::class.java){selected.changeServer(cmd,running.copy(serverRevision=1))}
            assertThrows(UserError::class.java){profile.changeServer(cmd,running.copy(status=Status.STARTING))}
        }
        assertThrows(UserError::class.java){profile.changeServer(Cmd.SelectServer(a,0),running)}
        assertThrows(UserError::class.java){profile.changeServer(Cmd.DeleteServer(a,0),running)}
    }

    @Test fun removingLastBackupDisablesFailoverAndDeletingLastNodeRequiresStoppedVpn(){
        val enabled=profile.changeServer(Cmd.AutoSwitch(true,0),running)
        assertTrue(enabled.autoSwitch)
        assertEquals(ProfileUpdate.STORAGE,profile.updateFor(enabled))
        val one=enabled.changeServer(Cmd.DeleteServer(b,0),running)
        assertTrue(one.autoSwitch)
        val only=one.changeServer(Cmd.DeleteServer(c,0),running)
        assertFalse(only.autoSwitch)
        assertThrows(UserError::class.java){only.changeServer(Cmd.DeleteServer(a,0),running)}
        assertNull(only.changeServer(Cmd.DeleteServer(a,0),UiState(node=a)).node)
    }

    @Test fun backupsNeverReachTheLiveProxyOrTheTimeline(){
        val active=profile.copy(autoSwitch=true)
        val cfg=Policy.config(active,File("/tmp/example"),12345,"test-local",emptyList())
        assertEquals(1,cfg.getJSONArray("proxies").length())
        assertEquals(a.host,cfg.getJSONArray("proxies").getJSONObject(0).getString("server"))
        val report=running.copy(events=listOf(TimelineItem(1,Event.SERVER_SELECTED),
            TimelineItem(2,Event.SERVER_FAILOVER))).timelineReport(3)
        assertTrue(report.contains("手动切换"))
        assertTrue(report.contains("自动切换"))
        for (node in listOf(b,c)) {
            assertFalse(cfg.toString().contains(node.password))
            assertFalse(cfg.toString().contains(node.host))
            assertFalse(report.contains(node.host))
            assertFalse(report.contains(node.password))
        }
    }

    @Test fun storageOnlyChangesNeverReloadOrPublishAnUnwrittenProfile(){
        for(next in listOf(profile.copy(backups=listOf(c)),profile.copy(autoSwitch=true),
            profile.copy(node=a.copy(name="new")))){
            var live=profile
            assertThrows(IOException::class.java){
                commitProfile(profile,next,{live=it},{fail("reloaded")},{throw IOException()},{fail("stopped")})
            }
            assertSame(profile,live)
            var saved:Profile?=null
            commitProfile(profile,next,{live=it},{fail("reloaded")},{saved=it},{fail("stopped")})
            assertSame(next,saved)
            assertSame(next,live)
        }
    }

    @Test fun failedSwitchRestoresTheOldRuntimeAndOnlySuccessfulApplyWrites(){
        val next=profile.changeServer(Cmd.SelectServer(c,0),running)
        for (failApply in listOf(false,true)){
            var live=profile
            var writes=0
            val starts=mutableListOf<Node?>()
            assertThrows(IOException::class.java){
                commitProfile(profile,next,{live=it},{
                    assertEquals(ProfileUpdate.RELOAD,it)
                    starts+=live.node
                    if(failApply && live===next)throw IOException()
                },{writes++;throw IOException()},{fail("rollback succeeded")})
            }
            assertSame(profile,live)
            assertEquals(listOf(c,a),starts)
            assertEquals(if(failApply)0 else 1,writes)
        }
    }

    @Test fun failedRecoveryStopsTheBrokenVpn(){
        var live=profile
        var stopped=false
        val next=profile.changeServer(Cmd.SelectServer(b,0),running)
        assertThrows(IOException::class.java){
            commitProfile(profile,next,{live=it},{throw IOException()},{fail("saved")},{stopped=true})
        }
        assertSame(profile,live)
        assertTrue(stopped)
    }
}
