package dev.roxi.app

import java.net.InetAddress

internal const val MAX_SERVERS=32
private const val STALE_SERVERS="服务器列表已变化，请核对后重试"

internal val Node.endpoint:String get()=if(':' in host)"[$host]:$port" else "$host:$port"
internal val Node.confirmationLabel:String get()=if(name.isBlank() || name==host)endpoint else "$name · $endpoint"

// Profiles.validate already checked that colon-containing values are numeric
// IPv6 literals. Never resolve DNS names or rewrite the displayed addresses.
private fun addressKey(value:String)=if(':' in value)requireNotNull(InetAddress.getByName(value).hostAddress) else value

internal fun Profile.checkedServers():Profile {
    checkUser(node!=null || backups.isEmpty(),"缺少当前服务器")
    val servers=listOfNotNull(node)+backups
    checkUser(servers.size<=MAX_SERVERS,"最多保存 $MAX_SERVERS 台服务器")
    checkUser(servers.distinctBy{it.copy(name="",host=addressKey(it.host),sni=addressKey(it.sni))}.size==servers.size,
        "该服务器配置已存在")
    return if(backups.isEmpty() && autoSwitch)copy(autoSwitch=false) else this
}

internal enum class EditTarget { CURRENT, BACKUP, PROMOTED, MISSING }

// A switch moves the same in-memory objects. Re-resolve the role on each
// render, then send the revision shown to the user with the save command.
internal fun UiState.editTarget(original:Node?,wasCurrent:Boolean)=when {
    original==null->if(node==null)EditTarget.CURRENT else EditTarget.BACKUP
    original===node->if(wasCurrent)EditTarget.CURRENT else EditTarget.PROMOTED
    backups.any{it===original}->EditTarget.BACKUP
    else->EditTarget.MISSING
}

// Resolve the intention against the current profile on the core thread. An
// old editor must never replace the newly selected server after a failover.
internal fun Profile.changeServer(cmd:Cmd.ServerChange,state:UiState):Profile {
    checkUser(!state.switching,"正在切换，请稍后重试")
    checkUser(cmd.revision==state.serverRevision,STALE_SERVERS)
    return when(cmd){
        is Cmd.Save->{
            val next=Profiles.validate(cmd.node)
            val active=cmd.original==node
            checkUser(!cmd.start || (active && state.status==Status.STOPPED),"请先选择服务器")
            when {
                active->copy(node=next)
                cmd.original==null->copy(backups=backups+next)
                else->{
                    val index=backups.indexOf(cmd.original)
                    checkUser(index>=0,STALE_SERVERS)
                    copy(backups=backups.toMutableList().apply{set(index,next)})
                }
            }
        }
        is Cmd.DeleteServer->if(cmd.target==node){
            checkUser(backups.isEmpty(),"请先切换到其他服务器")
            checkUser(state.status==Status.STOPPED,"请先停止 VPN")
            copy(node=null,autoSwitch=false)
        }else{
            checkUser(cmd.target in backups,STALE_SERVERS)
            copy(backups=backups-cmd.target)
        }
        is Cmd.SelectServer->{
            val index=backups.indexOf(cmd.target)
            checkUser(index>=0,STALE_SERVERS)
            copy(node=cmd.target,backups=backups.toMutableList().apply{set(index,requireNotNull(node))})
        }
        is Cmd.AutoSwitch->copy(autoSwitch=cmd.enabled)
    }.checkedServers()
}

internal enum class ProfileUpdate { STORAGE, RULES, RELOAD }

internal fun Profile.updateFor(next:Profile)=when {
    mode!=next.mode || node?.copy(name="")!=next.node?.copy(name="")->ProfileUpdate.RELOAD
    rules!=next.rules->ProfileUpdate.RULES
    else->ProfileUpdate.STORAGE
}

// The runtime reads the tentative profile while applying it. Publish to the UI
// only after the encrypted write succeeds. A storage-only edit leaves the
// live VPN and any pending manual diagnosis untouched.
internal fun commitProfile(
    previous:Profile,next:Profile,setProfile:(Profile)->Unit,apply:(ProfileUpdate)->Unit,
    persist:(Profile)->Unit,stop:()->Unit
):ProfileUpdate {
    val update=previous.updateFor(next)
    if(update==ProfileUpdate.STORAGE){
        persist(next)
        setProfile(next)
        return update
    }
    var applied=false
    setProfile(next)
    try {
        apply(update)
        applied=true
        persist(next)
    }catch(e:Throwable){
        setProfile(previous)
        // Failed rule validation already leaves the previous rules installed.
        if(update==ProfileUpdate.RELOAD || applied)runCatching{apply(update)}.onFailure{stop()}
        throw e
    }
    return update
}
