use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use std::{fs, io, thread};

use serde::{Deserialize, Serialize};

/// Port of the WoW login server.
const AUTH_PORT: u16 = 3724;

#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Realm {
    pub name: String,
    pub host: String,
    /// Client version the server expects, shown as a label.
    pub version: Option<String>,
    /// Found by the network scan.
    #[serde(default)]
    pub lan: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    #[serde(default, rename = "realm")]
    realms: Vec<Realm>,
}

/// Parses the configuration. Returns the usable realms and the names of the invalid ones.
pub fn parse(text: &str) -> Result<(Vec<Realm>, Vec<String>), toml::de::Error> {
    let config: Config = toml::from_str(text.trim_start_matches('\u{feff}'))?;
    let (realms, bad): (Vec<_>, Vec<_>) = config
        .realms
        .into_iter()
        .partition(|r| !r.name.is_empty() && valid_host(&r.host));
    Ok((realms, bad.into_iter().map(|r| r.name).collect()))
}

/// By name, ignoring case; the host settles equal names.
pub fn sort(realms: &mut [Realm]) {
    realms.sort_by_cached_key(|r| (r.name.to_lowercase(), r.host.clone()));
}

// The host goes verbatim into a file the game executes.
pub fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_:".contains(c))
}

/// Whether the login server behind a realmlist address accepts connections.
pub fn is_online(host: &str) -> bool {
    let port = host
        .rsplit_once(':')
        .and_then(|(name, port)| Some((name, port.parse().ok()?)));
    let addrs = match (host.parse::<IpAddr>(), port) {
        (Ok(ip), _) => Ok(vec![SocketAddr::from((ip, AUTH_PORT))]),
        (_, Some(with_port)) => with_port.to_socket_addrs().map(Iterator::collect),
        _ => (host, AUTH_PORT).to_socket_addrs().map(Iterator::collect),
    };
    addrs.is_ok_and(|addrs| {
        addrs
            .iter()
            .any(|a| TcpStream::connect_timeout(a, Duration::from_secs(3)).is_ok())
    })
}

/// Checks all hosts at once.
pub fn check(hosts: Vec<String>) -> Vec<(String, bool)> {
    let probes: Vec<_> = hosts
        .into_iter()
        .map(|host| {
            thread::spawn(move || {
                let online = is_online(&host);
                (host, online)
            })
        })
        .collect();
    probes.into_iter().filter_map(|p| p.join().ok()).collect()
}

/// The host's name as the router knows it, if reverse DNS has one.
fn lan_name(ip: Ipv4Addr) -> String {
    short_name(dns_lookup::lookup_addr(&ip.into()).ok())
}

fn short_name(found: Option<String>) -> String {
    match found {
        // An unresolved address comes back as the address itself.
        Some(name) if name.parse::<std::net::IpAddr>().is_err() => {
            // Drop the router's domain, as in `pc.lan`.
            name.split('.').next().unwrap_or_default().to_owned()
        }
        _ => "LAN realm".into(),
    }
}

/// How far to look for servers.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Scan {
    #[default]
    Off,
    Local,
    Wide,
}

// Higher overflows the Linux neighbour table on a /16, and servers get missed.
const SCAN_WORKERS: usize = 128;

/// The `/24` around each private address, or with `wide` the rest of its `/16`.
fn targets(ips: &[Ipv4Addr], wide: bool) -> BTreeSet<Ipv4Addr> {
    let private = || ips.iter().filter(|ip| ip.is_private());
    let local: BTreeSet<Ipv4Addr> = private()
        .flat_map(|ip| {
            let [a, b, c, _] = ip.octets();
            (1..255).map(move |d| Ipv4Addr::new(a, b, c, d))
        })
        .collect();
    if !wide {
        return local;
    }
    private()
        .flat_map(|ip| {
            let [a, b, ..] = ip.octets();
            (1..u16::MAX).map(move |n| {
                let [c, d] = n.to_be_bytes();
                Ipv4Addr::new(a, b, c, d)
            })
        })
        .filter(|ip| !local.contains(ip))
        .collect()
}

/// Finds machines that accept connections on the login port, until `cancel` is set.
pub fn scan_lan(wide: bool, cancel: &AtomicBool) -> io::Result<Vec<Realm>> {
    let ips: Vec<Ipv4Addr> = if_addrs::get_if_addrs()?
        .iter()
        .filter_map(|iface| match iface.ip() {
            IpAddr::V4(ip) => Some(ip),
            IpAddr::V6(_) => None,
        })
        .collect();
    let queue = Mutex::new(targets(&ips, wide).into_iter());
    let probe = || {
        let mut found = Vec::new();
        while !cancel.load(Ordering::Relaxed) {
            let Some(ip) = queue.lock().ok().and_then(|mut q| q.next()) else {
                break;
            };
            let addr = SocketAddr::from((ip, AUTH_PORT));
            if TcpStream::connect_timeout(&addr, Duration::from_millis(700)).is_ok() {
                found.push(Realm {
                    name: lan_name(ip),
                    host: ip.to_string(),
                    version: None,
                    lan: true,
                });
            }
        }
        found
    };
    Ok(thread::scope(|scope| {
        let workers: Vec<_> = (0..SCAN_WORKERS).map(|_| scope.spawn(probe)).collect();
        workers
            .into_iter()
            .filter_map(|w| w.join().ok())
            .flatten()
            .collect()
    }))
}

/// The client's realmlist files. TBC and WotLK keep one per locale, vanilla keeps it
/// beside Wow.exe.
fn realmlist_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = match fs::read_dir(dir.join("Data")) {
        Ok(entries) => entries
            .flatten()
            .map(|e| e.path().join("realmlist.wtf"))
            .filter(|p| p.is_file())
            .collect(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e),
    };
    if files.is_empty() {
        files.push(dir.join("realmlist.wtf"));
    }
    Ok(files)
}

/// The host in a `set realmlist` line, empty if it names none; `None` for other lines.
fn realmlist_host(line: &str) -> Option<&str> {
    let mut words = line.split_whitespace();
    let is_realmlist = words.next()?.eq_ignore_ascii_case("set")
        && words.next()?.eq_ignore_ascii_case("realmlist");
    is_realmlist.then(|| words.next().unwrap_or_default().trim_matches('"'))
}

/// The host the client in `dir` points at now.
pub fn read_realmlist(dir: &Path) -> Option<String> {
    let text = fs::read_to_string(realmlist_files(dir).ok()?.first()?).ok()?;
    // The client runs the file from top to bottom, so the last one counts.
    let host = text.lines().filter_map(realmlist_host).next_back()?;
    (!host.is_empty()).then(|| host.to_owned())
}

/// Points the client in `dir` at `host`.
pub fn write_realmlist(dir: &Path, host: &str) -> io::Result<()> {
    for file in realmlist_files(dir)? {
        let old = match fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        let mut new = format!("set realmlist {host}\r\n");
        // Keep other settings, such as `set patchlist`.
        for line in old.lines() {
            if realmlist_host(line).is_none() {
                new.push_str(line);
                new.push_str("\r\n");
            }
        }
        fs::write(&file, new)
            .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", file.display())))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_config() {
        let (realms, bad) = parse(
            r#"
            [[realm]]
            name = "ok"
            host = "x.org:3724"

            [[realm]]
            name = "injection"
            host = "a\nquit"
            "#,
        )
        .unwrap();
        assert_eq!(realms.len(), 1);
        assert_eq!(realms[0].host, "x.org:3724");
        assert_eq!(bad, ["injection"]);
        assert!(parse("[[realm]]\nname = \"no host\"").is_err());
    }

    #[test]
    fn sorts_by_name_then_host() {
        let (mut realms, _) =
            parse("realm = [{name='b',host='1'},{name='a',host='3'},{name='A',host='2'}]").unwrap();
        sort(&mut realms);
        let hosts: Vec<_> = realms.iter().map(|r| r.host.as_str()).collect();
        assert_eq!(hosts, ["2", "3", "1"]);
    }

    #[test]
    fn names_lan_hosts() {
        assert_eq!(short_name(Some("pc.lan".into())), "pc");
        assert_eq!(short_name(Some("192.168.1.2".into())), "LAN realm");
        assert_eq!(short_name(None), "LAN realm");
    }

    #[test]
    fn picks_scan_targets() {
        let ips = [Ipv4Addr::new(10, 7, 0, 169), Ipv4Addr::new(8, 8, 8, 8)];
        let (local, wide) = (targets(&ips, false), targets(&ips, true));
        assert_eq!(local.len(), 254);
        assert_eq!(local.len() + wide.len(), 65534);
        assert!(wide.contains(&Ipv4Addr::new(10, 7, 200, 1)));
        assert!(local.is_disjoint(&wide));
    }

    #[test]
    fn checks_online() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let host = server.local_addr().unwrap().to_string();
        assert!(is_online(&host));
        drop(server);
        assert!(!is_online(&host));
    }

    #[test]
    fn writes_realmlist() {
        let dir = std::env::temp_dir().join(format!("hearthstoned-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        assert_eq!(read_realmlist(&dir), None);
        write_realmlist(&dir, "one").unwrap();
        assert_eq!(read_realmlist(&dir).as_deref(), Some("one"));
        assert_eq!(
            fs::read_to_string(dir.join("realmlist.wtf")).unwrap(),
            "set realmlist one\r\n"
        );

        let locale = dir.join("Data/enUS");
        fs::create_dir_all(&locale).unwrap();
        let file = locale.join("realmlist.wtf");
        fs::write(&file, "SET realmList old\r\nset patchlist p\r\n").unwrap();
        assert_eq!(read_realmlist(&dir).as_deref(), Some("old"));
        write_realmlist(&dir, "two").unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "set realmlist two\r\nset patchlist p\r\n"
        );

        fs::remove_dir_all(&dir).unwrap();
    }
}
