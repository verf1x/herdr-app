use super::{Scan, Who};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};

fn socket(fd: &Path) -> Option<u64> {
    let name = fs::read_link(fd).ok()?;
    name.to_str()?
        .strip_prefix("socket:[")?
        .strip_suffix(']')?
        .parse()
        .ok()
}

// /proc prints each word of an address in host order, followed by a hex port.
fn local(s: &str) -> Option<u16> {
    let (address, port) = s.split_once(':')?;
    let word = |s: &str| u32::from_str_radix(s, 16).ok().map(u32::to_ne_bytes);
    let ip = match address.len() {
        8 => IpAddr::V4(Ipv4Addr::from(word(address)?)),
        32 if address.is_ascii() => {
            let mut ip = [0; 16];
            for (i, dst) in ip.chunks_exact_mut(4).enumerate() {
                dst.copy_from_slice(&word(&address[8 * i..8 * i + 8])?);
            }
            IpAddr::V6(Ipv6Addr::from(ip)).to_canonical()
        }
        _ => return None,
    };
    (ip.is_loopback() || ip.is_unspecified())
        .then(|| u16::from_str_radix(port, 16).ok())
        .flatten()
        .filter(|n| *n != 0)
}

type Listeners = BTreeMap<u64, (Who, PathBuf)>;

fn listed(line: &str, uid: u32) -> Option<(u64, &str)> {
    let mut fields = line.split_ascii_whitespace();
    let address = fields.nth(1)?;
    if fields.nth(1)? != "0A" || fields.nth(3)?.parse::<u32>().ok()? != uid {
        return None;
    }
    Some((fields.nth(1)?.parse().ok()?, address))
}

pub(super) fn read(scan: &mut Scan, commands: impl Iterator<Item = Who>) {
    let Ok(ns) = fs::read_link("/proc/self/ns/net") else {
        scan.partial = true;
        return;
    };
    let mut listeners = Listeners::new();
    let mut left = 8192usize;
    for who in commands {
        if scan.expired() {
            break;
        }
        let path = PathBuf::from(format!("/proc/{}", who.pid));
        if fs::read_link(path.join("ns/net")).as_ref().ok() != Some(&ns) {
            continue;
        }
        let Ok(entries) = fs::read_dir(path.join("fd")) else {
            scan.partial = true;
            continue;
        };
        for fd in entries.flatten() {
            if left == 0 || scan.expired() {
                scan.partial = true;
                break;
            }
            left -= 1;
            let file = fd.path();
            if let Some(inode) = socket(&file) {
                listeners.insert(inode, (who, file));
            }
        }
        if left == 0 || scan.expired() {
            break;
        }
    }

    // One bounded pass over the namespace tables only if a command has
    // sockets. Recheck the descriptor before accepting a matching inode.
    let uid = unsafe { libc::geteuid() };
    for table in ["/proc/self/net/tcp", "/proc/self/net/tcp6"] {
        if listeners.is_empty() || scan.expired() {
            break;
        }
        let table = match fs::File::open(table) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                scan.partial = true;
                continue;
            }
        };
        let mut lines = BufReader::new(table.take(4 << 20));
        let mut line = String::new();
        loop {
            line.clear();
            match lines.read_line(&mut line) {
                Ok(0) => {
                    scan.partial |= lines.get_ref().limit() == 0;
                    break;
                }
                Ok(_) => {}
                Err(_) => {
                    scan.partial = true;
                    break;
                }
            }
            if scan.expired() {
                break;
            }
            if let Some((inode, address)) = listed(&line, uid)
                && let Some((who, fd)) = listeners.remove(&inode)
                && let Some(port) = local(address)
                && socket(&fd) == Some(inode)
            {
                scan.add(who, port);
                if listeners.is_empty() {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_listeners_for_our_uid_and_local_addresses_qualify() {
        let line = "1: 0100007F:1F90 00000000:0000 0A 0:0 00:0 0 42 0 17 1";
        assert_eq!(listed(line, 42), Some((17, "0100007F:1F90")));
        assert!(listed(line, 43).is_none());
        assert!(listed(&line.replace(" 0A ", " 01 "), 42).is_none());
        let addr = |ip: [u8; 4]| format!("{:08X}:1F90", u32::from_ne_bytes(ip));
        assert_eq!(local(&addr([127, 0, 0, 1])), Some(8080));
        assert_eq!(local(&addr([0; 4])), Some(8080));
        assert_eq!(local(&addr([192, 0, 2, 1])), None);
        let v6 = format!("{:024}{}", 0, addr([0, 0, 0, 1]));
        assert_eq!(local(&v6), Some(8080));
        assert_eq!(local("00000000:0000"), None);
    }
}
