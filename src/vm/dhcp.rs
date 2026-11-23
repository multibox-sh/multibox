//! Parsing of macOS's `/var/db/dhcpd_leases`, used to find vfkit VMs'
//! addresses.

pub const LEASES: &str = "/var/db/dhcpd_leases";

/// Normalize a MAC address to lowercase two-digit octets (the lease file
/// drops leading zeros, e.g. `52:54:0:11:62:fe`).
fn normalize_mac(mac: &str) -> Option<String> {
    let octets: Vec<u8> = mac
        .split(':')
        .map(|o| u8::from_str_radix(o, 16).ok())
        .collect::<Option<_>>()?;
    (octets.len() == 6).then(|| {
        octets
            .iter()
            .map(|o| format!("{o:02x}"))
            .collect::<Vec<_>>()
            .join(":")
    })
}

fn is_ipv4(s: &str) -> bool {
    s.parse::<std::net::Ipv4Addr>().is_ok()
}

/// The IP address leased to `mac`, if any. The file is a sequence of
/// `{ key=value ... }` blocks.
pub fn lookup(leases: &str, mac: &str) -> Option<String> {
    let want = normalize_mac(mac)?;
    let (mut ip, mut hw) = (None, None);
    for line in leases.lines().map(str::trim) {
        if line == "{" {
            (ip, hw) = (None, None);
        } else if let Some(v) = line.strip_prefix("ip_address=") {
            ip = Some(v);
        } else if let Some(v) = line.strip_prefix("hw_address=") {
            hw = v.split_once(',').map(|(_, mac)| mac);
        } else if line == "}"
            && hw.and_then(normalize_mac).as_deref() == Some(want.as_str())
            && let Some(ip) = ip.filter(|ip| is_ipv4(ip))
        {
            return Some(ip.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEASES: &str = "{
\tname=other
\tip_address=192.168.64.4
\thw_address=1,52:54:0:aa:bb:cc
\tidentifier=1,52:54:0:aa:bb:cc
\tlease=0x6735f0a1
}
{
\tname=test
\thw_address=1,52:54:0:1:62:fe
\tip_address=192.168.64.5
\tlease=0x6735f0a2
}
";

    #[test]
    fn finds_lease() {
        assert_eq!(
            lookup(LEASES, "52:54:00:01:62:FE").as_deref(),
            Some("192.168.64.5")
        );
        assert_eq!(
            lookup(LEASES, "52:54:00:aa:bb:cc").as_deref(),
            Some("192.168.64.4")
        );
        assert_eq!(lookup(LEASES, "52:54:00:00:00:01"), None);
        assert_eq!(lookup(LEASES, "garbage"), None);
    }
}
