//! macOS IPv4/IPv6 default route fingerprint without sending packets.
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};

/// Local address and gateway of the default IPv4 route.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Network {
    pub local: Ipv4Addr,
    /// `None` for an on-link default route (no next hop).
    pub gateway: Option<Ipv4Addr>,
}

/// The current default IPv4 route, queried from the kernel routing table
/// without sending any packets.
pub(crate) fn current() -> Option<Network> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect(SocketAddr::from(([8, 8, 8, 8], 53))).ok()?;
    let local = match socket.local_addr().ok()? {
        SocketAddr::V4(v4) => *v4.ip(),
        SocketAddr::V6(_) => return None,
    };
    if local.is_unspecified() || local.is_loopback() {
        return None;
    }
    let gateway = default_ipv4_gateway();
    Some(Network { local, gateway })
}

/// Source address of the best IPv6 route towards a public address.
pub(crate) fn ipv6_source() -> Option<Ipv6Addr> {
    let target: Ipv6Addr = "2001:4860:4860::8888".parse().ok()?;
    let socket = UdpSocket::bind("[::]:0").ok()?;
    socket.connect(SocketAddr::from((target, 53))).ok()?;
    let local = match socket.local_addr().ok()? {
        SocketAddr::V6(v6) => *v6.ip(),
        SocketAddr::V4(_) => return None,
    };
    (!local.is_unspecified() && !local.is_loopback()).then_some(local)
}

/// Queries the BSD routing table (`CTL_NET / PF_ROUTE / NET_RT_FLAGS`) for
/// the default IPv4 route (`0.0.0.0/0`) gateway.
fn default_ipv4_gateway() -> Option<Ipv4Addr> {
    const RTF_UP: i32 = 0x1;
    const RTF_GATEWAY: i32 = 0x2;
    const RTA_DST: i32 = 0x1;
    const RTA_GATEWAY: i32 = 0x2;
    const RTA_NETMASK: i32 = 0x4;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct RtMetrics {
        rmx_locks: u32,
        rmx_mtu: u32,
        rmx_hopcount: u32,
        rmx_expire: i32,
        rmx_recvpipe: u32,
        rmx_sendpipe: u32,
        rmx_ssthresh: u32,
        rmx_rtt: u32,
        rmx_rttvar: u32,
        rmx_pksent: u32,
        rmx_state: u32,
        rmx_filler: [u32; 3],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct RtMsghdr {
        rtm_msglen: u16,
        rtm_version: u8,
        rtm_type: u8,
        rtm_index: u16,
        rtm_flags: i32,
        rtm_addrs: i32,
        rtm_pid: libc::pid_t,
        rtm_seq: i32,
        rtm_errno: i32,
        rtm_use: i32,
        rtm_inits: u32,
        rtm_rmx: RtMetrics,
    }

    let mut mib: [libc::c_int; 6] = [
        libc::CTL_NET,
        libc::PF_ROUTE,
        0,
        libc::AF_INET,
        libc::NET_RT_FLAGS,
        RTF_GATEWAY,
    ];
    let mut needed: usize = 0;
    // SAFETY: query routing table buffer size.
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as u32,
            std::ptr::null_mut(),
            &mut needed,
            std::ptr::null_mut(),
            0,
        )
    } != 0
        || needed == 0
    {
        return None;
    }
    let mut buf = vec![0u8; needed];
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as u32,
            buf.as_mut_ptr().cast(),
            &mut needed,
            std::ptr::null_mut(),
            0,
        )
    } != 0
    {
        return None;
    }

    fn roundup(sa_len: usize) -> usize {
        if sa_len == 0 {
            4
        } else {
            (sa_len + 3) & !3
        }
    }

    let hdr_size = std::mem::size_of::<RtMsghdr>();
    let mut offset = 0usize;
    while offset + hdr_size <= needed {
        // SAFETY: unaligned read of RtMsghdr from kernel-filled buffer.
        let rtm = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(offset).cast::<RtMsghdr>()) };
        let msglen = rtm.rtm_msglen as usize;
        if msglen < hdr_size || offset + msglen > needed {
            break;
        }
        if (rtm.rtm_flags & RTF_UP) != 0 && (rtm.rtm_addrs & (RTA_DST | RTA_GATEWAY)) == (RTA_DST | RTA_GATEWAY) {
            let mut sa_off = offset + hdr_size;
            let msg_end = offset + msglen;
            let mut dst: Option<Ipv4Addr> = None;
            let mut gw: Option<Ipv4Addr> = None;
            let mut netmask_zero = (rtm.rtm_addrs & RTA_NETMASK) == 0;
            for bit in 0..8 {
                let flag = 1 << bit;
                if (rtm.rtm_addrs & flag) == 0 {
                    continue;
                }
                if sa_off + 2 > msg_end {
                    break;
                }
                let sa_len = buf[sa_off] as usize;
                let sa_family = buf[sa_off + 1] as i32;
                let step = roundup(sa_len);
                if sa_off + step > msg_end {
                    break;
                }
                if flag == RTA_DST && sa_family == libc::AF_INET && sa_len >= std::mem::size_of::<libc::sockaddr_in>() {
                    let sin = unsafe {
                        std::ptr::read_unaligned(buf.as_ptr().add(sa_off).cast::<libc::sockaddr_in>())
                    };
                    dst = Some(Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr)));
                } else if flag == RTA_GATEWAY && sa_family == libc::AF_INET && sa_len >= std::mem::size_of::<libc::sockaddr_in>() {
                    let sin = unsafe {
                        std::ptr::read_unaligned(buf.as_ptr().add(sa_off).cast::<libc::sockaddr_in>())
                    };
                    let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                    if !ip.is_unspecified() {
                        gw = Some(ip);
                    }
                } else if flag == RTA_NETMASK {
                    if sa_len == 0 {
                        netmask_zero = true;
                    } else if sa_len >= 8 {
                        let mask = u32::from_be_bytes([
                            buf[sa_off + 4],
                            buf[sa_off + 5],
                            buf[sa_off + 6],
                            buf[sa_off + 7],
                        ]);
                        netmask_zero = mask == 0;
                    }
                }
                sa_off += step;
            }
            if dst == Some(Ipv4Addr::UNSPECIFIED) && netmask_zero && gw.is_some() {
                return gw;
            }
        }
        offset += msglen;
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fingerprint {
    ipv4: Option<Network>,
    ipv6: Option<Ipv6Addr>,
}

pub(crate) fn fingerprint() -> Fingerprint {
    Fingerprint {
        ipv4: current(),
        ipv6: ipv6_source(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_does_not_panic() {
        let fp = fingerprint();
        if let Some(net) = fp.ipv4 {
            assert!(!net.local.is_loopback());
            assert!(!net.local.is_unspecified());
        }
    }
}
