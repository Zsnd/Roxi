//! ICMP to the node's IP, independent of Hysteria 2 authentication.

use std::{
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    ptr::{from_ref, null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{GetLastError, HANDLE, INVALID_HANDLE_VALUE, NO_ERROR},
    NetworkManagement::{
        IpHelper::{
            ConvertInterfaceIndexToLuid, ConvertInterfaceLuidToAlias, GetBestInterfaceEx,
            ICMP_ECHO_REPLY, ICMPV6_ECHO_REPLY_LH, IP_BAD_DESTINATION, IP_REQ_TIMED_OUT,
            IP_SUCCESS, Icmp6CreateFile, Icmp6SendEcho2, IcmpCloseHandle, IcmpCreateFile,
            IcmpSendEcho,
        },
        Ndis::{IF_MAX_STRING_SIZE, NET_LUID_LH},
    },
    Networking::WinSock::{AF_INET, AF_INET6, SOCKADDR_IN, SOCKADDR_IN6, SOCKADDR_INET},
};

const TIMEOUT_MS: u32 = 1_000;
const PAYLOAD: &[u8] = b"Roxi";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PingResult {
    Measured {
        median_ms: u32,
        received: u8,
        ipv6: bool,
    },
    NoReply,
    Unavailable,
}

/// Blocking. Keep DNS and all three echo requests off the UI thread.
pub fn node_ping(host: &str) -> PingResult {
    let host = host.trim();
    let host = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    if host.is_empty() {
        return PingResult::Unavailable;
    }
    let Ok(addresses) = (host, 0).to_socket_addrs() else {
        return PingResult::Unavailable;
    };

    // Preserve the system's address order. Never combine samples from different IPs.
    for addr in addresses {
        if !is_candidate(addr.ip()) {
            continue;
        }
        let destination = socket_address(addr);
        let Some(index) = direct_interface(&destination) else {
            continue;
        };
        // SAFETY: Each family has its own creation function and uses IcmpCloseHandle.
        let handle = unsafe {
            if addr.is_ipv6() {
                Icmp6CreateFile()
            } else {
                IcmpCreateFile()
            }
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            continue;
        }
        let samples = std::array::from_fn(|_| echo(handle, &destination));
        // SAFETY: All requests were synchronous, no outstanding references remain.
        unsafe { IcmpCloseHandle(handle) };
        if direct_interface(&destination) != Some(index) {
            return PingResult::Unavailable;
        }
        return summarize(samples, addr.is_ipv6());
    }
    PingResult::Unavailable
}

fn is_candidate(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    if ip.is_unspecified() || ip.is_multicast() {
        return false;
    }
    // Exclude the entire fake-IP pools, including IPv4-mapped IPv6 addresses.
    match ip {
        IpAddr::V4(ip) => !ip.is_broadcast() && !matches!(ip.octets(), [198, 18 | 19, ..]),
        IpAddr::V6(ip) => !matches!(ip.segments(), [0xfdfe, 0xdcba, 0x9876, ..]),
    }
}

fn socket_address(addr: SocketAddr) -> SOCKADDR_INET {
    match addr {
        SocketAddr::V4(v4) => {
            let mut dest = SOCKADDR_IN {
                sin_family: AF_INET,
                ..Default::default()
            };
            dest.sin_addr.S_un.S_addr = u32::from_ne_bytes(v4.ip().octets());
            SOCKADDR_INET { Ipv4: dest }
        }
        SocketAddr::V6(v6) => {
            let mut dest = SOCKADDR_IN6 {
                sin6_family: AF_INET6,
                ..Default::default()
            };
            dest.sin6_addr.u.Byte = v6.ip().octets();
            dest.Anonymous.sin6_scope_id = v6.scope_id();
            SOCKADDR_INET { Ipv6: dest }
        }
    }
}

fn is_tun(alias: &str) -> bool {
    alias
        .split_whitespace()
        .next()
        .is_some_and(super::network::is_tun_name)
}

fn direct_interface(destination: &SOCKADDR_INET) -> Option<u32> {
    let mut index = 0;
    let mut luid = NET_LUID_LH::default();
    let mut alias = [0u16; IF_MAX_STRING_SIZE as usize + 1];
    // SAFETY: Both variants begin with the address family. Outputs are initialized
    // only on success and the alias buffer length is in UTF-16 code units.
    unsafe {
        if GetBestInterfaceEx(from_ref(destination).cast(), &mut index) != NO_ERROR
            || ConvertInterfaceIndexToLuid(index, &mut luid) != NO_ERROR
            || ConvertInterfaceLuidToAlias(&luid, alias.as_mut_ptr(), alias.len()) != NO_ERROR
        {
            return None;
        }
    }
    let len = alias.iter().position(|&c| c == 0)?;
    let alias = String::from_utf16(&alias[..len]).ok()?;
    (!alias.is_empty() && !is_tun(&alias)).then_some(index)
}

fn echo(handle: HANDLE, destination: &SOCKADDR_INET) -> Result<u32, u32> {
    // Aligned storage for either reply header, the echoed data and ICMP errors.
    let mut buffer = [0u64; 32];
    let reply = buffer.as_mut_ptr().cast();
    let size = size_of_val(&buffer) as u32;
    let data = PAYLOAD.as_ptr().cast();
    let len = PAYLOAD.len() as u16;
    // SAFETY: The family tag selects the initialized socket variant and matching
    // reply type. The request is synchronous. Only inspect a returned reply.
    let (status, from_target, rtt) = unsafe {
        if destination.si_family == AF_INET {
            let target = destination.Ipv4.sin_addr.S_un.S_addr;
            if IcmpSendEcho(handle, target, data, len, null(), reply, size, TIMEOUT_MS) == 0 {
                return Err(GetLastError());
            }
            let response = &*reply.cast::<ICMP_ECHO_REPLY>();
            (
                response.Status,
                response.Address == target,
                response.RoundTripTime,
            )
        } else {
            let source = SOCKADDR_IN6 {
                sin6_family: AF_INET6,
                ..Default::default()
            };
            let target = &destination.Ipv6;
            if Icmp6SendEcho2(
                handle,
                null_mut(),
                None,
                null(),
                &source,
                target,
                data,
                len,
                null(),
                reply,
                size,
                TIMEOUT_MS,
            ) == 0
            {
                return Err(GetLastError());
            }
            let response = &*reply.cast::<ICMPV6_ECHO_REPLY_LH>();
            let address = response.Address.sin6_addr;
            (
                response.Status,
                address == target.sin6_addr.u.Word,
                response.RoundTripTime,
            )
        }
    };
    match status {
        IP_SUCCESS if from_target => Ok(rtt),
        IP_SUCCESS => Err(IP_BAD_DESTINATION),
        other => Err(other),
    }
}

fn summarize(samples: [Result<u32, u32>; 3], ipv6: bool) -> PingResult {
    let mut valid = samples.map(Result::ok);
    valid.sort_unstable();
    let (median_ms, received) = match valid {
        [Some(_), Some(median), Some(_)] => (median, 3),
        [None, Some(a), Some(b)] => (a.midpoint(b), 2),
        [None, None, Some(only)] => (only, 1),
        _ if samples.contains(&Err(IP_REQ_TIMED_OUT)) => return PingResult::NoReply,
        _ => return PingResult::Unavailable,
    };
    PingResult::Measured {
        median_ms,
        received,
        ipv6,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_lost_packets_and_keeps_real_zero() {
        let timeout = Err(IP_REQ_TIMED_OUT);
        let denied = Err(windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED);
        assert_eq!(summarize([timeout; 3], false), PingResult::NoReply);
        assert_eq!(summarize([denied; 3], false), PingResult::Unavailable);
        for (samples, median_ms, received) in [
            ([Ok(97), Ok(11), Ok(10)], 11, 3),
            ([Ok(8), timeout, Ok(12)], 10, 2),
            ([timeout, Ok(0), timeout], 0, 1),
        ] {
            assert_eq!(
                summarize(samples, true),
                PingResult::Measured {
                    median_ms,
                    received,
                    ipv6: true
                }
            );
        }
    }

    #[test]
    fn rejects_fake_ip_and_non_unicast_without_probing() {
        for host in [
            "",
            "198.18.0.1",
            "198.19.255.255",
            "::ffff:198.18.0.1",
            "[fdfe:dcba:9876:ffff::1]",
            "0.0.0.0",
            "::",
            "224.0.0.1",
            "ff02::1",
            "255.255.255.255",
        ] {
            assert_eq!(node_ping(host), PingResult::Unavailable);
        }
        for host in ["198.17.255.255", "198.20.0.0", "fdfe:dcba:9875::1"] {
            assert!(is_candidate(host.parse().unwrap()));
        }
    }

    #[test]
    fn rejects_virtual_adapter_alias() {
        assert!(is_tun("Roxi"));
        assert!(is_tun("roxi 2"));
        assert!(is_tun("RouteX"));
        assert!(is_tun("routex 2"));
        assert!(!is_tun("Ethernet"));
    }

    #[test]
    #[ignore = "requires local IPv4 and IPv6 loopback"]
    fn windows_loopback() {
        for (host, expected_v6) in [("127.0.0.1", false), ("[::1]", true)] {
            let result = node_ping(host);
            assert!(
                matches!(result, PingResult::Measured { received: 3, ipv6, .. } if ipv6 == expected_v6),
                "{result:?}"
            );
        }
    }
}
