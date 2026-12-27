//! An anonymous Windows job owns only our children. The process blocks reading
//! stdin until the job is armed, so a crash cannot leave a configured orphan.
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    io::{self, Write},
    net::{Ipv4Addr, Ipv6Addr, UdpSocket},
    os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::{Child, Command, Stdio},
    ptr,
    thread::sleep,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR},
    NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
    },
    Networking::WinSock::AF_INET,
    System::{JobObjects::*, Threading::CREATE_NO_WINDOW},
};

pub(super) struct Managed {
    child: Child,
    job: OwnedHandle,
    deadline: Instant,
}

fn job() -> Result<OwnedHandle> {
    // SAFETY: default security, anonymous object. The returned handle has one owner.
    let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error().into());
    }
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: raw is kept alive by handle, and the buffer matches the specified class.
    if unsafe {
        SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
    Ok(handle)
}

impl Managed {
    fn spawn(command: &mut Command) -> Result<Self> {
        let deadline = Instant::now() + Duration::from_secs(12);
        let job = job().context("无法创建 Windows 进程作业")?;
        let child = command
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("无法启动 Mihomo")?;
        let process = Self {
            child,
            job,
            deadline,
        };
        // SAFETY: both handle owners live until the end of this function or longer.
        if unsafe {
            AssignProcessToJobObject(process.job.as_raw_handle(), process.child.as_raw_handle())
        } == 0
        {
            return Err(io::Error::last_os_error()).context("无法将核心加入专属进程作业");
        }
        Ok(process)
    }

    pub(super) fn launch(exe: &Path, work: &Path, config: &Value, check: bool) -> Result<Self> {
        Self::launch_checked(
            exe,
            work,
            config,
            check,
            config["tun"]["enable"] == true,
            &|| false,
        )
    }
    pub(super) fn deadline(&self) -> Instant {
        self.deadline
    }
    pub(super) fn launch_checked(
        exe: &Path,
        work: &Path,
        config: &Value,
        check: bool,
        tun: bool,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Self> {
        ensure!(!cancel(), "已取消连接");
        let mut cmd = Command::new(exe);
        cmd.current_dir(work).arg("-d").arg(work).args(["-f", "-"]);
        // The bootstrap config intentionally omits TUN. Keep its IPv6 pool
        // and routes on later applies even if the initial uplink is IPv4-only.
        // Do not force IPv6 on a host without an IPv6 stack.
        if tun && UdpSocket::bind((Ipv6Addr::LOCALHOST, 0)).is_ok() {
            cmd.env("SKIP_SYSTEM_IPV6_CHECK", "true");
        }
        if check {
            cmd.arg("-t");
        }
        let mut managed = Self::spawn(&mut cmd)?;
        // Do not echo the configuration, pass it through argv, or write it to disk.
        let mut input = managed.child.stdin.take().context("无法打开核心输入管道")?;
        let data = serde_json::to_vec(config)?;
        let writer = std::thread::Builder::new()
            .name("core-stdin".into())
            .spawn(move || input.write_all(&data))?;
        while !writer.is_finished() {
            let cancelled = cancel();
            if cancelled || Instant::now() >= managed.deadline {
                // SAFETY: the job is owned by this instance. Closing all
                // inherited pipe readers releases a blocked WriteFile.
                unsafe {
                    TerminateJobObject(managed.job.as_raw_handle(), 1);
                }
                managed.terminate();
                let _ = writer.join();
                ensure!(!cancelled, "已取消连接");
                bail!("核心配置传输超时");
            }
            sleep(Duration::from_millis(10));
        }
        writer
            .join()
            .map_err(|_| anyhow::anyhow!("配置写入线程已退出"))?
            .context("核心配置传输失败")?;
        Ok(managed)
    }

    pub(super) fn validate_mrs(exe: &Path, work: &Path, kind: &str, file: &str) -> Result<()> {
        let target = work.join(format!("{kind}.check"));
        let mut cmd = Command::new(exe);
        cmd.current_dir(work)
            .args(["convert-ruleset", kind, "mrs", file])
            .arg(&target);
        Self::spawn(&mut cmd)?.expect_success()?;
        ensure!(target.metadata()?.len() > 256, "规则文件没有有效条目");
        Ok(())
    }

    pub(super) fn expect_success(&mut self) -> Result<()> {
        self.wait_checked(&|| false)
    }
    pub(super) fn wait_checked(&mut self, cancel: &dyn Fn() -> bool) -> Result<()> {
        while Instant::now() < self.deadline {
            ensure!(!cancel(), "已取消连接");
            if let Some(status) = self.child.try_wait()? {
                ensure!(
                    status.success(),
                    "核心校验失败，请检查版本、服务器和规则格式"
                );
                return Ok(());
            }
            sleep(Duration::from_millis(20));
        }
        bail!("核心校验超时")
    }

    pub(super) fn running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub(super) fn terminate(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    /// Check the local listener's PID before handing over the controller
    /// credential or directing Windows traffic to a newly allocated port.
    pub(super) fn owns_ports(&self, mixed: u16, controller: u16) -> Result<bool> {
        let mut bytes = 4096u32;
        loop {
            ensure!(bytes < 64 * 1024 * 1024, "系统 TCP 表超出上限");
            let mut buf = vec![0_u32; (bytes as usize).div_ceil(4)];
            // SAFETY: GetExtendedTcpTable writes at most bytes to aligned storage.
            let error = unsafe {
                GetExtendedTcpTable(
                    buf.as_mut_ptr().cast(),
                    &mut bytes,
                    0,
                    AF_INET as u32,
                    TCP_TABLE_OWNER_PID_LISTENER,
                    0,
                )
            };
            if error == ERROR_INSUFFICIENT_BUFFER {
                continue;
            }
            if error != NO_ERROR {
                return Err(io::Error::from_raw_os_error(error as i32))
                    .context("无法核实本机监听端口");
            }
            let count = buf[0] as usize;
            ensure!(
                count <= (buf.len() * 4 - 4) / size_of::<MIB_TCPROW_OWNER_PID>(),
                "TCP 表长度无效"
            );
            // SAFETY: the first DWORD is the count. The row consists only of
            // DWORD fields and the bounds were checked above.
            let rows = unsafe {
                std::slice::from_raw_parts(
                    buf.as_ptr().add(1).cast::<MIB_TCPROW_OWNER_PID>(),
                    count,
                )
            };
            let mut found = [false, false];
            for row in rows {
                let port = u16::from_be(row.dwLocalPort as u16);
                if port != mixed && port != controller {
                    continue;
                }
                if row.dwLocalAddr.to_ne_bytes() != Ipv4Addr::LOCALHOST.octets()
                    && row.dwOwningPid != self.child.id()
                {
                    continue;
                }
                ensure!(
                    row.dwOwningPid == self.child.id()
                        && row.dwLocalAddr.to_ne_bytes() == Ipv4Addr::LOCALHOST.octets(),
                    "代理或控制端口归属异常，未接管网络"
                );
                found[usize::from(port == controller)] = true;
            }
            return Ok(found == [true, true]);
        }
    }
}

impl Drop for Managed {
    fn drop(&mut self) {
        self.terminate();
    }
}
