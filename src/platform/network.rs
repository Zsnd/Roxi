//! Read dual-stack adapter and route state through IP Helper. Wintun owns the
//! virtual device lifetime. Never reset a physical adapter's DNS or routes.

use super::{Session, is_admin, load, persist, recovery_pending};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    ffi::CStr,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::Path,
    ptr::{null, null_mut},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_NO_DATA, ERROR_NOT_FOUND, NO_ERROR},
    NetworkManagement::{IpHelper::*, Ndis::IfOperStatusUp},
    Networking::WinSock::*,
};

const NAME: &str = "Roxi";

// RouteX is accepted for conflict detection and recovery, never for a new capture.
pub(super) fn is_tun_name(name: &str) -> bool {
    name.eq_ignore_ascii_case(NAME) || name.eq_ignore_ascii_case("RouteX")
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
struct Adapter {
    guid: String,
    luid: u64,
    name: String,
    description: String,
    kind: u32,
    up: bool,
    ips: Vec<IpAddr>,
    dns: Vec<IpAddr>,
}

impl Adapter {
    fn tunnel(&self) -> bool {
        let description = self.description.to_ascii_lowercase();
        matches!(
            self.kind,
            IF_TYPE_TUNNEL | IF_TYPE_PPP | IF_TYPE_PROP_VIRTUAL
        ) || [
            "wireguard",
            "wintun",
            "tap-windows",
            "openvpn",
            "vpn",
            "tailscale",
            "tun adapter",
        ]
        .iter()
        .any(|s| description.contains(s))
    }

    fn reserved_name(&self) -> bool {
        is_tun_name(&self.name)
    }

    fn same_interface(&self, other: &Self) -> bool {
        self.name.eq_ignore_ascii_case(&other.name)
            && self.guid == other.guid
            && self.luid == other.luid
            && self.description == other.description
            && self.kind == other.kind
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Route {
    luid: u64,
    destination: IpAddr,
    prefix: u8,
    gateway: IpAddr,
    metric: u32,
    protocol: i32,
}

impl Route {
    fn read(row: &MIB_IPFORWARD_ROW2) -> Option<Self> {
        // SAFETY: Windows sets InterfaceLuid.Value in each table row.
        Some(Self {
            luid: unsafe { row.InterfaceLuid.Value },
            destination: inet(&row.DestinationPrefix.Prefix)?,
            prefix: row.DestinationPrefix.PrefixLength,
            gateway: inet(&row.NextHop)?,
            metric: row.Metric,
            protocol: row.Protocol,
        })
    }

    // sing-tun uses metric zero and either a default route or its public
    // split-default range. Exclude connected networks and user-added routes.
    fn capture_prefix(&self) -> bool {
        if self.metric != 0 || self.prefix > 8 {
            return false;
        }
        let expected = if self.prefix == 0 {
            0
        } else {
            1u8 << (8 - self.prefix)
        };
        match self.destination {
            IpAddr::V4(v4) => v4.octets() == [expected, 0, 0, 0],
            IpAddr::V6(v6) => u128::from(v6) == (expected as u128) << 120,
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct Snapshot {
    previous: Network,
    acquired: Option<(Adapter, Vec<Route>)>,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct Network {
    adapters: Vec<Adapter>,
    routes: Vec<Route>,
}

impl Network {
    fn read() -> Result<Self> {
        Ok(Self::snapshot(
            adapters()?,
            route_table()?.iter().filter_map(Route::read).collect(),
        ))
    }

    fn snapshot(mut adapters: Vec<Adapter>, mut routes: Vec<Route>) -> Self {
        adapters.sort_unstable_by_key(|a| a.luid);
        routes.sort_unstable();
        Self { adapters, routes }
    }

    fn defaults(&self) -> impl Iterator<Item = &Route> {
        self.routes.iter().filter(|r| {
            r.prefix == 0
                && self
                    .adapters
                    .iter()
                    .any(|a| a.up && a.kind != IF_TYPE_SOFTWARE_LOOPBACK && a.luid == r.luid)
        })
    }

    fn has_uplink(&self) -> bool {
        self.defaults().any(|r| {
            self.adapters.iter().any(|a| {
                a.luid == r.luid
                    && !a.reserved_name()
                    && a.ips.iter().any(|ip| {
                        ip.is_ipv4() == r.destination.is_ipv4()
                            && !ip.is_unspecified()
                            && !ip.is_loopback()
                            && !ip.is_multicast()
                            && match ip {
                                IpAddr::V4(v4) => !v4.is_link_local(),
                                IpAddr::V6(v6) => !v6.is_unicast_link_local(),
                            }
                    })
            })
        })
    }

    // Mihomo drops the optional IPv6 configuration on IPv4-only machines.
    // Windows assigns link-local addresses even when IPv6 has no uplink.
    fn needs_ipv6(&self) -> bool {
        self.defaults().any(|r| r.destination.is_ipv6())
            || self.adapters.iter().filter(|a| a.up).any(|a| {
                a.ips.iter().any(|ip| {
                    matches!(ip, IpAddr::V6(v6)
                        if !v6.is_unicast_link_local() && !v6.is_loopback()
                            && !v6.is_unspecified() && !v6.is_multicast()
                            && v6.to_ipv4_mapped().is_none())
                })
            })
    }

    // TUN ownership checks deliberately include virtual and local addresses.
    // A DIRECT dial needs a source and a default route on the same uplink.
    fn direct_ipv4_only(&self, hardware: impl Fn(u64) -> bool) -> bool {
        let mut ipv4 = false;
        for a in self.adapters.iter().filter(|a| {
            a.up && !a.reserved_name() && a.kind != IF_TYPE_SOFTWARE_LOOPBACK && a.luid != 0
        }) {
            let has_default = |destination: IpAddr| {
                self.routes
                    .iter()
                    .any(|r| r.luid == a.luid && r.prefix == 0 && r.destination == destination)
            };
            // A VPN may split ::/0 into two /1 routes. Any route covering
            // the whole global unicast range 2000::/3 is enough here.
            let public_v6 = Ipv6Addr::new(0x2000, 0, 0, 0, 0, 0, 0, 0);
            if self.routes.iter().any(|r| {
                r.luid == a.luid
                    && r.prefix <= 3
                    && matches!(r.destination, IpAddr::V6(v6)
                        if ipnet::Ipv6Net::new(v6, r.prefix).is_ok_and(|n| n.contains(&public_v6)))
            }) && a
                .ips
                .iter()
                .any(|ip| matches!(ip, IpAddr::V6(v6) if v6.segments()[0] & 0xe000 == 0x2000))
            {
                return false;
            }
            if !ipv4
                && !a.tunnel()
                && has_default(Ipv4Addr::UNSPECIFIED.into())
                && a.ips.iter().any(|ip| {
                    matches!(ip, IpAddr::V4(v4) if (1..224).contains(&v4.octets()[0])
                        && !v4.is_loopback() && !v4.is_link_local())
                })
                && hardware(a.luid)
            {
                ipv4 = true;
            }
        }
        ipv4
    }

    // Multiple candidates indicate conflicting sessions. Never select one
    // according to the order in which IP Helper enumerated the adapters.
    fn sole_tun(&self) -> Option<&Adapter> {
        let mut found = self.adapters.iter().filter(|a| a.reserved_name());
        let one = found.next()?;
        found.next().is_none().then_some(one)
    }

    fn preflight(&self) -> Result<String> {
        ensure!(
            !self.adapters.iter().any(Adapter::reserved_name),
            "检测到现有的 TUN 网卡，请先检查网络修复或关闭冲突程序"
        );
        let mut defaults = self.defaults().map(|r| r.luid).collect::<Vec<_>>();
        defaults.sort();
        defaults.dedup();
        ensure!(
            !defaults.is_empty(),
            "未发现活动的默认网络路由，暂时无法启用 TUN"
        );
        let mut warnings = Vec::new();
        if defaults.len() > 1 {
            warnings.push("检测到多条默认网络路径");
        }
        if self.adapters.iter().any(|a| a.up && a.tunnel()) {
            warnings.push("检测到其他 VPN 或虚拟隧道，可能发生路由冲突");
        }
        Ok(warnings.join("。"))
    }

    fn fingerprint(&self) -> String {
        let mut h = DefaultHasher::new();
        for a in &self.adapters {
            if a.up && !a.reserved_name() && a.kind != IF_TYPE_SOFTWARE_LOOPBACK {
                a.hash(&mut h);
                for r in self.defaults().filter(|r| r.luid == a.luid) {
                    r.hash(&mut h);
                }
            }
        }
        format!("{:016x}", h.finish())
    }
}

fn inet(addr: &SOCKADDR_INET) -> Option<IpAddr> {
    // SAFETY: si_family is common to both union arms. The OS writes addresses
    // in network order, so use the bytes in memory, not the host integer value.
    unsafe {
        match addr.si_family {
            AF_INET => Some(Ipv4Addr::from(addr.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes()).into()),
            AF_INET6 => Some(Ipv6Addr::from(addr.Ipv6.sin6_addr.u.Byte).into()),
            _ => None,
        }
    }
}

// SAFETY: caller holds the GetAdaptersAddresses backing buffer.
unsafe fn ip(addr: SOCKET_ADDRESS) -> Option<IpAddr> {
    if addr.lpSockaddr.is_null() || addr.iSockaddrLength < 2 {
        return None;
    }
    unsafe {
        match (*addr.lpSockaddr).sa_family {
            AF_INET if addr.iSockaddrLength as usize >= size_of::<SOCKADDR_IN>() => {
                inet(&SOCKADDR_INET {
                    Ipv4: addr.lpSockaddr.cast::<SOCKADDR_IN>().read_unaligned(),
                })
            }
            AF_INET6 if addr.iSockaddrLength as usize >= size_of::<SOCKADDR_IN6>() => {
                inet(&SOCKADDR_INET {
                    Ipv6: addr.lpSockaddr.cast::<SOCKADDR_IN6>().read_unaligned(),
                })
            }
            _ => None,
        }
    }
}

// SAFETY: caller supplies a nullable, NUL-terminated IP Helper string.
unsafe fn name(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe {
        let mut len = 0;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }
}

fn adapters() -> Result<Vec<Adapter>> {
    let mut size = 15 * 1024u32;
    for _ in 0..4 {
        let count = (size as usize).div_ceil(size_of::<IP_ADAPTER_ADDRESSES_LH>());
        let mut storage = vec![IP_ADAPTER_ADDRESSES_LH::default(); count];
        let mut ptr = storage.as_mut_ptr();
        let mut result = Vec::new();
        // SAFETY: storage is naturally aligned and large enough for the requested
        // byte count. All linked data is copied before the buffer is dropped.
        unsafe {
            match GetAdaptersAddresses(
                AF_UNSPEC.into(),
                GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_INCLUDE_ALL_INTERFACES,
                null(),
                ptr,
                &mut size,
            ) {
                ERROR_BUFFER_OVERFLOW => continue,
                ERROR_NO_DATA => return Ok(result),
                NO_ERROR => (),
                e => {
                    return Err(io::Error::from_raw_os_error(e as i32)).context("读取网络接口失败");
                }
            }
            while !ptr.is_null() {
                let a = &*ptr;
                let mut dns = Vec::new();
                let mut ns = a.FirstDnsServerAddress;
                while !ns.is_null() {
                    dns.extend(ip((*ns).Address));
                    ns = (*ns).Next;
                }
                let mut ips = Vec::new();
                let mut addr = a.FirstUnicastAddress;
                while !addr.is_null() {
                    ips.extend(ip((*addr).Address));
                    addr = (*addr).Next;
                }
                ips.sort();
                result.push(Adapter {
                    name: name(a.FriendlyName),
                    description: name(a.Description),
                    guid: if a.AdapterName.is_null() {
                        String::new()
                    } else {
                        CStr::from_ptr(a.AdapterName.cast())
                            .to_string_lossy()
                            .into_owned()
                    },
                    luid: a.Luid.Value,
                    kind: a.IfType,
                    up: a.OperStatus == IfOperStatusUp,
                    ips,
                    dns,
                });
                ptr = a.Next;
            }
        }
        return Ok(result);
    }
    bail!("网络接口正在切换，请稍后重试")
}

fn route_table() -> Result<Vec<MIB_IPFORWARD_ROW2>> {
    let mut ptr = null_mut();
    // SAFETY: GetIpForwardTable2 returns a table with a flexible array member.
    // Copy all the rows, then release the original with the matching allocator.
    unsafe {
        let code = GetIpForwardTable2(AF_UNSPEC, &mut ptr);
        if code != NO_ERROR {
            return Err(io::Error::from_raw_os_error(code as i32)).context("读取双栈路由失败");
        }
        ensure!(!ptr.is_null(), "未返回 Windows 路由表");
        let start = (&raw const (*ptr).Table).cast::<MIB_IPFORWARD_ROW2>();
        let entries = std::slice::from_raw_parts(start, (*ptr).NumEntries as usize).to_vec();
        FreeMibTable(ptr.cast());
        Ok(entries)
    }
}

pub fn network_id() -> String {
    Network::read().map(|n| n.fingerprint()).unwrap_or_default()
}

pub fn same_uplink(expected: &str) -> bool {
    Network::read().is_ok_and(|n| n.has_uplink() && n.fingerprint() == expected)
}

fn hardware_interface(luid: u64) -> bool {
    let mut row = MIB_IF_ROW2::default();
    row.InterfaceLuid.Value = luid;
    // SAFETY: initialized row with a LUID from the same IP Helper snapshot.
    // Bit zero is HardwareInterface, even for virtual Ethernet adapters.
    unsafe {
        GetIfEntry2(&mut row) == NO_ERROR && row.InterfaceAndOperStatusFlags._bitfield & 1 != 0
    }
}

pub fn network_state() -> (String, bool) {
    Network::read()
        .map(|n| (n.fingerprint(), n.direct_ipv4_only(hardware_interface)))
        .unwrap_or_default()
}

pub fn tun_preflight(dir: &Path) -> Result<String> {
    ensure!(
        !matches!(load(dir)?, Some(Session::Tun(_))),
        "请先恢复上一次 TUN 会话"
    );
    Network::read()?.preflight()
}

pub fn begin_tun(dir: &Path) -> Result<()> {
    ensure!(is_admin(), "启用 TUN 需要管理员权限");
    ensure!(!recovery_pending(dir), "请先恢复上一次网络设置");
    let previous = Network::read()?;
    previous.preflight()?;
    persist(
        dir,
        &Session::Tun(Snapshot {
            previous,
            acquired: None,
        }),
    )
}

impl Snapshot {
    // Also used to validate v0.5.1 recovery journals, which could contain
    // only part of the expected routes. Never use this alone to go live.
    fn capture_record(&self, current: &Network) -> Option<(Adapter, Vec<Route>)> {
        let a = current
            .sole_tun()
            .filter(|a| a.up && !a.guid.is_empty() && a.luid != 0)?;
        if self
            .previous
            .adapters
            .iter()
            .any(|old| old.luid == a.luid || old.guid == a.guid)
        {
            return None;
        }
        let routes = current
            .routes
            .iter()
            .filter(|r| r.luid == a.luid && r.capture_prefix() && !self.previous.routes.contains(r))
            .cloned()
            .collect::<Vec<_>>();
        if !routes.iter().any(|r| r.prefix <= 1) {
            return None;
        }
        Some((a.clone(), routes))
    }

    // Windows sing-tun creates a /0 for each configured family. A partial
    // split route, the physical NIC's default or another tunnel cannot count.
    fn complete(&self, current: &Network, routes: &[Route]) -> bool {
        let has_default = |v6| {
            routes.iter().any(|r| {
                r.prefix == 0
                    && r.capture_prefix()
                    && r.destination.is_ipv6() == v6
                    && r.gateway.is_ipv6() == v6
            })
        };
        has_default(false)
            && (has_default(true) || (!self.previous.needs_ipv6() && !current.needs_ipv6()))
    }

    fn identify(&self, current: &Network) -> Option<(Adapter, Vec<Route>)> {
        let (a, mut routes) = self.capture_record(current)?;
        if !a.name.eq_ignore_ascii_case(NAME)
            || self
                .acquired
                .as_ref()
                .is_some_and(|(old, _)| !old.same_interface(&a))
        {
            return None;
        }
        routes.retain(|r| r.prefix == 0);
        self.complete(current, &routes).then_some((a, routes))
    }

    fn owns(&self, current: &Network) -> bool {
        let Some((adapter, captured)) = &self.acquired else {
            return false;
        };
        adapter.name.eq_ignore_ascii_case(NAME)
            && current
                .sole_tun()
                .is_some_and(|a| a.up && a.same_interface(adapter))
            && self.complete(current, captured)
            && captured
                .iter()
                .all(|r| r.luid == adapter.luid && current.routes.contains(r))
    }

    fn validate_record(&self) -> Result<()> {
        let (adapter, routes) = self
            .acquired
            .as_ref()
            .context("上次 TUN 接管尚未确认，请先检查并恢复网络")?;
        let recorded = Network {
            adapters: vec![adapter.clone()],
            routes: routes.clone(),
        };
        ensure!(
            self.capture_record(&recorded).as_ref() == self.acquired.as_ref(),
            "上次 TUN 接管记录无效，请先检查并恢复网络"
        );
        Ok(())
    }

    fn has_residue(&self, current: &Network) -> bool {
        if current.adapters.iter().any(Adapter::reserved_name) {
            return true;
        }
        if let Some((adapter, _)) = &self.acquired {
            return current
                .adapters
                .iter()
                .any(|a| a.guid == adapter.guid || a.luid == adapter.luid)
                || current.routes.iter().any(|r| r.luid == adapter.luid);
        }
        // The start may have failed before a journaled identity existed.
        // Wait for new orphan defaults to retire, but never claim them.
        current.routes.iter().any(|r| {
            r.prefix == 0
                && r.capture_prefix()
                && !self.previous.routes.contains(r)
                && !current.adapters.iter().any(|a| a.luid == r.luid)
        })
    }

    fn verify_released(&self, current: &Network) -> Result<()> {
        self.validate_record()?;
        ensure!(
            !self.has_residue(current),
            "仍有上次 TUN 网卡或路由，请先检查并恢复网络"
        );
        Ok(())
    }

    fn cleanup_candidates<'a>(&'a self, current: &Network) -> Result<&'a [Route]> {
        let Some(now) = current.sole_tun() else {
            // A failed start may never have created a device. For confirmed
            // captures the missing friendly name alone cannot prove release.
            if self.acquired.is_some() {
                self.verify_released(current)?;
            } else {
                ensure!(
                    !self.has_residue(current),
                    "仍有未确认归属的接管路由，请稍后修复"
                );
            }
            return Ok(&[]);
        };
        let (a, routes) = self
            .acquired
            .as_ref()
            .context("未确认残留网卡归属，已保留系统设置。请确认核心退出后重试")?;
        self.validate_record()?;
        ensure!(a.same_interface(now), "同名网卡已更换，未修改该网卡");
        ensure!(!now.up, "TUN 虚拟网卡仍在运行，请等待原核心退出后重试");
        Ok(routes)
    }
}

/// A name alone does not establish ownership. Never replace the baseline
/// when polling: a replacement interface must not adopt the old journal.
pub fn owns_tun(dir: &Path) -> Result<bool> {
    match load(dir)? {
        Some(Session::Tun(state)) => Ok(state.owns(&Network::read()?)),
        _ => Ok(false),
    }
}

pub fn confirm_tun(dir: &Path) -> Result<()> {
    let Some(Session::Tun(mut state)) = load(dir)? else {
        bail!("缺少 TUN 接管前的网络记录")
    };
    let deadline = Instant::now() + Duration::from_millis(2500);
    loop {
        if let Some(owned) = state.identify(&Network::read()?) {
            state.acquired = Some(owned);
            return persist(dir, &Session::Tun(state));
        }
        ensure!(Instant::now() < deadline, "TUN 网卡或系统接管路由未就绪");
        thread::sleep(Duration::from_millis(125));
    }
}

pub(super) fn verify_login(state: &Snapshot) -> Result<()> {
    state.verify_released(&Network::read()?)
}

fn wait_for_retirement(state: &Snapshot) -> Result<Network> {
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        let net = Network::read()?;
        if !state.has_residue(&net) || Instant::now() >= until {
            return Ok(net);
        }
        thread::sleep(Duration::from_millis(125));
    }
}

pub(super) fn restore(state: &Snapshot) -> Result<String> {
    // Normal shutdown closes the Wintun handle. Give Windows time to retire the
    // device and its DNS configuration before considering any manual clean-up.
    let mut current = wait_for_retirement(state)?;
    let candidates = state.cleanup_candidates(&current)?;
    if !candidates.is_empty() {
        ensure!(is_admin(), "需要管理员权限清理本次 TUN 残留路由");
        for row in route_table()? {
            if let Some(r) = Route::read(&row)
                && r.capture_prefix()
                && candidates.contains(&r)
            {
                // Recheck ownership at the write boundary. The interface
                // could have been removed, replaced or re-enabled meanwhile.
                let latest = Network::read()?;
                if !state.cleanup_candidates(&latest)?.contains(&r) || !latest.routes.contains(&r) {
                    continue;
                }
                // SAFETY: only rows returned by IP Helper and matched against
                // the post-start manifest of this exact, inactive adapter.
                let code = unsafe { DeleteIpForwardEntry2(&row) };
                if !matches!(code, NO_ERROR | ERROR_NOT_FOUND) {
                    return Err(io::Error::from_raw_os_error(code as i32))
                        .context("清理 TUN 路由失败");
                }
            }
        }
        // Route deletion does not imply that Windows has released the
        // interface. Give it a bounded grace period, never uninstall a device.
        current = wait_for_retirement(state)?;
    }
    finish_cleanup(state, &current)
}

fn finish_cleanup(state: &Snapshot, current: &Network) -> Result<String> {
    // An inactive adapter still prevents a fresh TUN start. Returning an
    // error keeps both the durable journal and the manual repair action.
    ensure!(
        !state.has_residue(current),
        "TUN 网卡或路由尚未释放，请稍后重试修复"
    );
    let changed = state
        .previous
        .defaults()
        .any(|old| !current.routes.contains(old))
        || state.previous.adapters.iter().any(|old| {
            current
                .adapters
                .iter()
                .any(|a| old.guid == a.guid && a.dns != old.dns)
        });
    Ok(if changed {
        "TUN 已停止，原网络的 DNS 或默认路由发生变化，已保留新设置"
    } else {
        "TUN 已停止，原网卡和网络设置已保留"
    }
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{model::Capture, platform::prepare_login_with};

    fn sample(name: &str, luid: u64) -> Adapter {
        Adapter {
            guid: format!("device-{luid}"),
            name: name.into(),
            luid,
            kind: IF_TYPE_ETHERNET_CSMACD,
            up: true,
            description: "test".into(),
            ips: vec!["192.0.2.1".parse().unwrap()],
            dns: vec!["192.0.2.53".parse().unwrap()],
        }
    }

    fn default_route(luid: u64) -> Route {
        Route {
            luid,
            destination: Ipv4Addr::UNSPECIFIED.into(),
            prefix: 0,
            gateway: "192.0.2.254".parse().unwrap(),
            metric: 0,
            protocol: MIB_IPPROTO_NETMGMT,
        }
    }

    fn default_v6(luid: u64) -> Route {
        Route {
            destination: Ipv6Addr::UNSPECIFIED.into(),
            gateway: "fe80::1".parse().unwrap(),
            ..default_route(luid)
        }
    }

    #[test]
    fn backup_checks_require_a_non_roxi_uplink_and_matching_source() {
        let mut network = Network::snapshot(
            vec![sample(NAME, 1), sample("LAN", 2)],
            vec![default_route(1)],
        );
        assert!(!network.has_uplink());
        network.routes.push(default_v6(2));
        assert!(!network.has_uplink());
        network.routes.push(default_route(2));
        assert!(network.has_uplink());
        network.adapters[1].up = false;
        assert!(!network.has_uplink());
        assert!(!Network::default().has_uplink());
    }

    #[test]
    fn direct_ipv4_only_needs_a_working_ipv4_interface() {
        assert!(!Network::default().direct_ipv4_only(|_| true));
        let mut net = Network::snapshot(vec![sample("Wi-Fi", 1)], vec![default_route(2)]);
        assert!(!net.direct_ipv4_only(|_| true));
        net.routes.push(default_route(1));
        assert!(net.direct_ipv4_only(|_| true));
        assert!(!net.direct_ipv4_only(|_| false), "virtual Ethernet only");
        net.adapters[0].up = false;
        assert!(!net.direct_ipv4_only(|_| true));
        net.adapters[0].up = true;
        net.adapters[0].ips = vec!["169.254.1.2".parse().unwrap(), Ipv4Addr::LOCALHOST.into()];
        assert!(!net.direct_ipv4_only(|_| true));
        net.adapters[0] = sample("VPN", 1);
        net.adapters[0].description = "WireGuard Tunnel".to_owned();
        assert!(!net.direct_ipv4_only(|_| true));
        net.adapters[0] = sample("loopback", 1);
        net.adapters[0].kind = IF_TYPE_SOFTWARE_LOOPBACK;
        assert!(!net.direct_ipv4_only(|_| true));
    }

    #[test]
    fn direct_ipv4_only_follows_physical_routes_across_network_changes() {
        let mut net = Network::snapshot(vec![sample("Wi-Fi", 1)], vec![default_route(1)]);
        for (id, name) in [(2, NAME), (3, "RouteX")] {
            let mut tun = sample(name, id);
            tun.ips.push("2001:db8::1".parse().unwrap());
            net.adapters.push(tun);
            net.routes.push(default_v6(id));
        }
        net.adapters[0].ips.push("fe80::2".parse().unwrap());
        net.adapters[0].ips.push("fd00::2".parse().unwrap());
        net.routes.push(default_v6(1));
        assert!(net.direct_ipv4_only(|_| true));
        let mut other = sample("Ethernet", 4);
        other.ips = vec!["2001:db8::2".parse().unwrap()];
        net.adapters.push(other);
        assert!(
            net.direct_ipv4_only(|_| true),
            "route and source on different links"
        );
        let mut split = net.clone();
        split.adapters.last_mut().unwrap().kind = IF_TYPE_TUNNEL;
        for destination in ["::", "8000::"] {
            split.routes.push(Route {
                prefix: 1,
                destination: destination.parse().unwrap(),
                ..default_v6(4)
            });
        }
        assert!(!split.direct_ipv4_only(|_| true), "VPN split default");
        net.routes.push(Route {
            prefix: 3,
            destination: "2000::".parse().unwrap(),
            ..default_v6(4)
        });
        assert!(!net.direct_ipv4_only(|_| true), "public IPv6 route");
        net.routes.pop();
        net.routes.push(default_v6(4));
        assert!(
            !net.direct_ipv4_only(|_| true),
            "IPv6 is available on another link"
        );
        net.adapters.last_mut().unwrap().kind = IF_TYPE_TUNNEL;
        assert!(!net.direct_ipv4_only(|luid| luid == 1), "VPN has IPv6");
        net.adapters.last_mut().unwrap().up = false;
        assert!(net.direct_ipv4_only(|_| true));
        net.adapters[0].ips.push("2001:db8::3".parse().unwrap());
        assert!(!net.direct_ipv4_only(|_| true), "dual stack");
        net.routes.retain(|r| r.destination.is_ipv6());
        assert!(!net.direct_ipv4_only(|_| true), "IPv6 only");
    }

    #[test]
    fn removing_routes_alone_cannot_complete_tun_recovery() {
        for alias in [NAME, "RouteX"] {
            let adapter = sample(alias, 2);
            let state = Snapshot {
                previous: Network::default(),
                acquired: Some((adapter.clone(), vec![default_route(2)])),
            };
            let mut after = Network {
                adapters: vec![adapter],
                routes: vec![],
            };
            after.adapters[0].up = false;
            assert!(
                finish_cleanup(&state, &after).is_err(),
                "the adapter still blocks the next TUN start"
            );
            after.adapters.clear();
            after.routes.push(default_route(2));
            assert!(finish_cleanup(&state, &after).is_err());
            after.routes.clear();
            assert!(finish_cleanup(&state, &after).is_ok());
        }
    }

    #[test]
    fn fingerprint_ignores_enumeration_order_but_detects_route_changes() {
        let mut net = Network {
            adapters: vec![sample("LAN", 1), sample("Wi-Fi", 2)],
            routes: vec![default_route(1), default_route(2), default_route(1)],
        };
        net.routes[2].metric = 42;
        let id = Network::snapshot(net.adapters.clone(), net.routes.clone()).fingerprint();
        net.routes.reverse();
        net.adapters.reverse();
        let mut net = Network::snapshot(net.adapters, net.routes);
        assert_eq!(net.fingerprint(), id);
        net.routes[0].metric += 1;
        assert_ne!(net.fingerprint(), id);
        net.routes[0].metric -= 1;
        let original = net.routes[0].gateway;
        net.routes[0].gateway = "192.0.2.2".parse().unwrap();
        assert_ne!(net.fingerprint(), id);
        net.routes[0].gateway = original;
        net.adapters[0].dns.clear();
        assert_ne!(net.fingerprint(), id);
    }

    #[test]
    fn windows_adapter_and_route_enumeration_is_read_only() {
        let n = Network::read().unwrap();
        assert!(!n.adapters.is_empty());
        assert!(
            n.adapters
                .iter()
                .any(|a| a.ips.iter().any(IpAddr::is_loopback))
        );
        assert_eq!(n.fingerprint().len(), 16);
    }

    #[test]
    fn tun_requires_complete_default_routes_for_enabled_families() {
        let mut state = Snapshot {
            previous: Network {
                adapters: vec![sample("LAN", 1)],
                routes: vec![default_route(1)],
            },
            acquired: None,
        };
        let mut net = state.previous.clone();
        let mut tun = sample(NAME, 2);
        tun.ips.push("fe80::123".parse().unwrap());
        net.adapters.push(tun);
        net.routes.push(default_route(2));
        state.acquired = state.identify(&net);
        assert!(state.owns(&net)); // No routable IPv6 address.
        net.adapters[1]
            .ips
            .push("fdfe:dcba:9876::1".parse().unwrap());
        assert!(state.identify(&net).is_none());
        assert!(!state.owns(&net));
        let six = Route {
            destination: "::".parse().unwrap(),
            gateway: "fdfe:dcba:9876::2".parse().unwrap(),
            ..default_route(2)
        };
        net.routes.push(six.clone());
        state.acquired = state.identify(&net);
        assert!(state.owns(&net));
        assert!(net.direct_ipv4_only(|_| true));
        let mut dual = net.clone();
        dual.adapters[0].ips.push("2001:db8::4".parse().unwrap());
        dual.routes.push(default_v6(1));
        assert!(state.owns(&dual));
        assert!(!dual.direct_ipv4_only(|_| true));
        dual.routes
            .retain(|r| r.luid != 2 || r.destination.is_ipv4());
        assert!(!state.owns(&dual));
        net.routes.remove(1); // Physical IPv4 is still present.
        assert!(state.identify(&net).is_none());
        assert!(!state.owns(&net));
        net.routes.push(Route {
            destination: "128.0.0.0".parse().unwrap(),
            prefix: 1,
            ..default_route(2)
        });
        assert!(state.identify(&net).is_none());
        net.routes[2] = default_route(2);
        net.routes[1].destination = "8000::".parse().unwrap();
        net.routes[1].prefix = 1;
        assert!(state.identify(&net).is_none());

        // The physical uplink may enable IPv6 before Wintun finishes configuring.
        net.adapters[1] = sample(NAME, 2);
        net.adapters[0].ips.push("2001:db8::1".parse().unwrap());
        net.routes.remove(1);
        assert!(state.identify(&net).is_none());
    }

    #[test]
    fn failed_start_waits_for_unowned_orphan_default_without_deleting_it() {
        let state = Snapshot {
            previous: Network {
                adapters: vec![sample("LAN", 1)],
                routes: vec![default_route(1)],
            },
            acquired: None,
        };
        let mut current = state.previous.clone();
        assert!(state.cleanup_candidates(&current).unwrap().is_empty());
        current.routes.push(default_route(2));
        assert!(state.cleanup_candidates(&current).is_err());
        current.routes.pop();
        assert!(state.cleanup_candidates(&current).unwrap().is_empty());
    }

    #[test]
    fn manual_repair_refuses_renamed_and_orphaned_legacy_capture() {
        let mut old = sample(NAME, 2);
        old.ips.push("fdfe:dcba:9876::1".parse().unwrap());
        // Older versions may have recorded an incomplete dual-stack capture.
        let state = Snapshot {
            previous: Network::default(),
            acquired: Some((old, vec![default_route(2)])),
        };
        let mut net = Network {
            adapters: vec![sample("renamed", 2)],
            routes: vec![default_route(2)],
        };
        assert!(state.cleanup_candidates(&net).is_err());
        net.adapters.clear();
        assert!(state.cleanup_candidates(&net).is_err());
        net.routes.clear();
        assert!(state.cleanup_candidates(&net).unwrap().is_empty());
        assert!(state.verify_released(&net).is_ok());
        let mut replacement = sample(NAME, 3);
        replacement.up = false;
        net.adapters.push(replacement);
        assert!(state.cleanup_candidates(&net).is_err());
    }

    #[test]
    fn ownership_requires_the_same_live_interface_and_all_acquired_routes() {
        let mut state = Snapshot {
            previous: Network::default(),
            acquired: None,
        };
        let mut net = Network {
            adapters: vec![sample(NAME, 3)],
            routes: vec![default_route(3)],
        };
        let route6 = Route {
            destination: "::".parse().unwrap(),
            gateway: "fd00::1".parse().unwrap(),
            ..default_route(3)
        };
        net.routes.push(route6);
        assert!(!state.owns(&net));
        state.acquired = state.identify(&net);
        assert!(state.owns(&net));
        net.adapters[0].up = false;
        assert!(!state.owns(&net));
        net.adapters[0].up = true;
        net.adapters[0].guid = "changed".into();
        assert!(!state.owns(&net));
        net.adapters[0] = sample(NAME, 3);
        net.routes.push(default_route(8));
        assert!(state.owns(&net));
        net.routes.remove(1);
        assert!(!state.owns(&net));
    }

    #[test]
    fn only_capture_prefixes_may_be_removed() {
        let mut route = default_route(2);
        for (dest, bits, allowed) in [
            ("0.0.0.0", 0, true),
            ("::", 0, true),
            ("128.0.0.0", 1, true),
            ("4000::", 2, true),
            ("1.0.0.0", 8, true),
            ("10.0.0.0", 8, false),
            ("fd00::", 8, false),
            ("192.0.2.0", 24, false),
            ("::1", 128, false),
        ] {
            route.destination = dest.parse().unwrap();
            route.prefix = bits;
            assert_eq!(route.capture_prefix(), allowed, "{dest}/{bits}");
        }
        let mut changed = default_route(2);
        changed.metric = 12;
        assert!(!changed.capture_prefix());
    }

    #[test]
    fn default_gateways_tunnels_and_named_adapter_collisions() {
        let mut net = Network::default();
        assert!(net.preflight().is_err());
        net.adapters.push(sample("Wi-Fi", 1));
        net.routes.push(default_route(1));
        assert_eq!(net.preflight().unwrap(), "");
        let home = net.fingerprint();
        net.routes[0].gateway = "192.0.2.250".parse().unwrap();
        assert_ne!(net.fingerprint(), home);
        let mut vpn = sample("office", 2);
        vpn.kind = IF_TYPE_TUNNEL;
        net.adapters.push(vpn);
        net.routes.push(default_route(2));
        let warning = net.preflight().unwrap();
        assert!(warning.contains("VPN") && warning.contains("多条"));
        for name in ["routex", "ROXI"] {
            net.adapters.push(sample(name, 3));
            assert!(net.preflight().is_err());
            net.adapters.pop();
        }
    }

    #[test]
    fn legacy_tun_is_recoverable_but_never_adopted_by_roxi() {
        let old = sample("RouteX", 2);
        let mut net = Network {
            adapters: vec![old.clone()],
            routes: vec![default_route(2)],
        };
        let mut state = Snapshot {
            previous: Network::default(),
            acquired: None,
        };
        assert!(state.identify(&net).is_none());
        state.acquired = Some((old, net.routes.clone()));
        let state: Snapshot = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert!(state.validate_record().is_ok());
        assert!(!state.owns(&net));
        assert!(state.cleanup_candidates(&net).is_err());
        net.adapters[0].up = false;
        assert_eq!(state.cleanup_candidates(&net).unwrap(), &[default_route(2)]);
        net.adapters[0].name = "Roxi".into();
        assert!(state.cleanup_candidates(&net).is_err());
        net.adapters[0].name = "RouteX".into();
        net.adapters.push(sample("Roxi", 3));
        assert!(state.cleanup_candidates(&net).is_err());
        net.adapters.remove(0);
        net.routes.clear();
        assert!(state.verify_released(&net).is_err());
        net.adapters.clear();
        assert!(state.verify_released(&net).is_ok());
    }

    #[test]
    fn roxi_rejects_concurrent_or_renamed_tunnels() {
        let mut net = Network {
            adapters: vec![sample("Roxi", 4)],
            routes: vec![default_route(4)],
        };
        let mut state = Snapshot {
            previous: Network::default(),
            acquired: None,
        };
        state.acquired = state.identify(&net);
        assert!(state.owns(&net));
        net.adapters.push(sample("RouteX", 6));
        assert!(!state.owns(&net));
        assert!(state.identify(&net).is_none());
        net.adapters.pop();
        net.adapters[0].name = "RouteX".into();
        assert!(!state.owns(&net));
        net.adapters[0].up = false;
        assert!(state.cleanup_candidates(&net).is_err());
    }

    #[test]
    fn login_requires_a_confirmed_tun_with_no_remaining_interface_or_routes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let login = |net: &Network| {
            prepare_login_with(
                dir.path(),
                Capture::Tun,
                |_| unreachable!(),
                |state| state.verify_released(net),
            )
        };
        let mut net = Network {
            adapters: vec![sample("LAN", 1)],
            routes: vec![default_route(1)],
        };
        let mut state = Snapshot {
            previous: net.clone(),
            acquired: None,
        };
        assert!(state.verify_released(&net).is_err());
        state.acquired = Some((sample(NAME, 2), vec![default_route(3)]));
        assert!(state.verify_released(&net).is_err());

        net.adapters.push(sample(NAME, 2));
        net.routes.push(default_route(2));
        state.acquired = state.identify(&net);
        persist(dir.path(), &Session::Tun(state))?;
        assert!(login(&net).is_err());
        net.adapters.pop();
        assert!(login(&net).is_err()); // orphaned route
        net.routes.pop();
        net.adapters.push(sample("renamed", 2));
        assert!(login(&net).is_err());
        net.adapters[1] = sample(NAME, 3);
        assert!(login(&net).is_err()); // replacement interface
        assert!(recovery_pending(dir.path()));
        net.adapters.pop();
        login(&net)?;
        assert!(!recovery_pending(dir.path()));
        Ok(())
    }

    #[test]
    fn cleanup_requires_session_identity_and_inactive_link() {
        let mut state = Snapshot {
            previous: Network {
                adapters: vec![sample("LAN", 1)],
                routes: vec![default_route(1)],
            },
            acquired: None,
        };
        let mut net = state.previous.clone();
        let original = net.fingerprint();
        net.adapters.push(sample(NAME, 2));
        net.routes.push(default_route(2));
        assert_eq!(original, net.fingerprint());
        assert!(state.cleanup_candidates(&net).is_err());
        state.acquired = state.identify(&net);
        assert!(state.cleanup_candidates(&net).is_err());
        net.adapters[1].up = false;
        let mut custom = default_route(2);
        custom.prefix = 24;
        net.routes.push(custom);
        assert_eq!(state.cleanup_candidates(&net).unwrap(), &[default_route(2)]);
        net.adapters[1].guid = "someone-else".into();
        assert!(state.cleanup_candidates(&net).is_err());
        net.adapters.pop();
        assert!(state.cleanup_candidates(&net).is_err());
        net.routes.retain(|r| r.luid != 2);
        assert!(state.cleanup_candidates(&net).unwrap().is_empty());
    }
}
