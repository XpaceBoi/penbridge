//! Network interface discovery, default-route prioritization, mDNS hostname, and QR rendering.

use std::ffi::CStr;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::Path;

use qrcode::render::unicode;
use qrcode::QrCode;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalInterface {
    pub name: String,
    pub ip: Ipv4Addr,
}

/// Detects the kernel's default-route source IPv4 address without sending any packets.
pub fn default_route_ipv4() -> Option<Ipv4Addr> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("1.1.1.1:80").ok()?;
    match sock.local_addr().ok()? {
        SocketAddr::V4(v4) => {
            let ip = *v4.ip();
            if ip.is_loopback() || ip.is_unspecified() {
                None
            } else {
                Some(ip)
            }
        }
        SocketAddr::V6(_) => None,
    }
}

fn is_virtual_interface(name: &str) -> bool {
    const VIRTUAL_PREFIXES: &[&str] = &[
        "docker",
        "virbr",
        "br-",
        "veth",
        "tun",
        "tap",
        "tailscale",
        "wg",
        "cni",
        "flannel",
        "podman",
        "lxc",
        "vmnet",
        "vboxnet",
    ];
    VIRTUAL_PREFIXES.iter().any(|p| name.starts_with(p))
}

fn is_preferred_physical(name: &str) -> bool {
    name.starts_with("wl")
        || name.starts_with("en")
        || name.starts_with("eth")
        || name.starts_with("usb")
}

/// Sorts interfaces so the active default-route IP comes first, then physical/USB LAN,
/// and virtual/VPN/container interfaces (`docker*`, `virbr*`, `veth*`, `tun*`, etc.) come last.
pub fn prioritize_interfaces(ifaces: &mut [LocalInterface], default_ip: Option<Ipv4Addr>) {
    ifaces.sort_by(|a, b| {
        let rank = |iface: &LocalInterface| -> u8 {
            if default_ip.is_some_and(|ip| ip == iface.ip) {
                0
            } else if is_virtual_interface(&iface.name) {
                3
            } else if is_preferred_physical(&iface.name) {
                1
            } else {
                2
            }
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.name.cmp(&b.name))
    });
}

/// Lists all active non-loopback IPv4 interfaces, ordered with the default-route interface first.
pub fn list_ipv4_interfaces() -> Vec<LocalInterface> {
    let mut result = Vec::new();
    unsafe {
        let mut ifaddrs: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifaddrs) != 0 || ifaddrs.is_null() {
            return result;
        }
        let mut cur = ifaddrs;
        while !cur.is_null() {
            let ifa = &*cur;
            if !ifa.ifa_addr.is_null()
                && (ifa.ifa_flags as i32 & libc::IFF_UP) != 0
                && (ifa.ifa_flags as i32 & libc::IFF_LOOPBACK) == 0
                && (*ifa.ifa_addr).sa_family as i32 == libc::AF_INET
            {
                let sin = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                let name = CStr::from_ptr(ifa.ifa_name)
                    .to_string_lossy()
                    .into_owned();
                if !ip.is_unspecified() && !result.iter().any(|x: &LocalInterface| x.ip == ip) {
                    result.push(LocalInterface { name, ip });
                }
            }
            cur = ifa.ifa_next;
        }
        libc::freeifaddrs(ifaddrs);
    }
    let default_ip = default_route_ipv4();
    prioritize_interfaces(&mut result, default_ip);
    result
}

/// Returns `<hostname>.local` for mDNS if the host has a usable non-localhost name.
pub fn local_mdns_hostname() -> Option<String> {
    let raw = std::fs::read_to_string("/etc/hostname")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| {
            let mut buf = [0u8; 256];
            let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
            if rc == 0 {
                let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                Some(String::from_utf8_lossy(&buf[..end]).into_owned())
            } else {
                None
            }
        })?;

    let trimmed = raw.trim().trim_end_matches('.');
    let base = trimmed.strip_suffix(".local").unwrap_or(trimmed);
    if base.is_empty() || base.eq_ignore_ascii_case("localhost") {
        None
    } else {
        Some(format!("{base}.local"))
    }
}

/// Returns `true` if `avahi-daemon` appears active on this host to advertise `.local` mDNS.
pub fn avahi_daemon_active() -> bool {
    Path::new("/run/avahi-daemon/socket").exists()
        || Path::new("/var/run/avahi-daemon/socket").exists()
}

pub fn render_qr_terminal(url: &str) -> String {
    match QrCode::new(url.as_bytes()) {
        Ok(code) => code
            .render::<unicode::Dense1x2>()
            .dark_color(unicode::Dense1x2::Light)
            .light_color(unicode::Dense1x2::Dark)
            .quiet_zone(true)
            .build(),
        Err(_) => url.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prioritizes_default_route_and_physical_over_virtual_interfaces() {
        let mut ifaces = vec![
            LocalInterface {
                name: "docker0".into(),
                ip: Ipv4Addr::new(172, 17, 0, 1),
            },
            LocalInterface {
                name: "tun0".into(),
                ip: Ipv4Addr::new(10, 8, 0, 2),
            },
            LocalInterface {
                name: "veth1a2b".into(),
                ip: Ipv4Addr::new(172, 18, 0, 5),
            },
            LocalInterface {
                name: "br-99ab".into(),
                ip: Ipv4Addr::new(172, 19, 0, 1),
            },
            LocalInterface {
                name: "wlp2s0".into(),
                ip: Ipv4Addr::new(192, 168, 1, 42),
            },
            LocalInterface {
                name: "enp3s0".into(),
                ip: Ipv4Addr::new(192, 168, 1, 50),
            },
        ];

        // Even when enp3s0 is the active default route, it must sort first.
        prioritize_interfaces(&mut ifaces, Some(Ipv4Addr::new(192, 168, 1, 50)));
        assert_eq!(ifaces[0].name, "enp3s0");
        assert_eq!(ifaces[1].name, "wlp2s0");
        // All virtual/VPN interfaces must appear after physical ones.
        let virtual_names: Vec<&str> = ifaces[2..].iter().map(|i| i.name.as_str()).collect();
        assert!(virtual_names.contains(&"docker0"));
        assert!(virtual_names.contains(&"tun0"));
        assert!(virtual_names.contains(&"veth1a2b"));
        assert!(virtual_names.contains(&"br-99ab"));
    }

    #[test]
    fn prioritizes_wifi_over_virtual_when_default_route_unknown() {
        let mut ifaces = vec![
            LocalInterface {
                name: "tailscale0".into(),
                ip: Ipv4Addr::new(100, 64, 0, 1),
            },
            LocalInterface {
                name: "virbr0".into(),
                ip: Ipv4Addr::new(192, 168, 122, 1),
            },
            LocalInterface {
                name: "wg0".into(),
                ip: Ipv4Addr::new(10, 0, 0, 2),
            },
            LocalInterface {
                name: "wlan0".into(),
                ip: Ipv4Addr::new(192, 168, 0, 15),
            },
        ];
        prioritize_interfaces(&mut ifaces, None);
        assert_eq!(ifaces[0].name, "wlan0");
    }
}
