use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{fs, io, thread};

use serde::Deserialize;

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

/// Finds machines on the local networks that accept connections on the login port.
pub fn scan_lan() -> io::Result<Vec<Realm>> {
    let mut targets = BTreeSet::new();
    for iface in if_addrs::get_if_addrs()? {
        if let std::net::IpAddr::V4(ip) = iface.ip()
            && ip.is_private()
        {
            let [a, b, c, _] = ip.octets();
            // shortcut: assumes /24 subnets, use the interface netmask if LANs are larger.
            targets.extend((1..255).map(|d| Ipv4Addr::new(a, b, c, d)));
        }
    }
    let probes: Vec<_> = targets
        .into_iter()
        .map(|ip| {
            thread::spawn(move || {
                let addr = SocketAddr::from((ip, AUTH_PORT));
                TcpStream::connect_timeout(&addr, Duration::from_millis(700))
                    .is_ok()
                    .then(|| Realm {
                        name: lan_name(ip),
                        host: ip.to_string(),
                        version: None,
                        lan: true,
                    })
            })
        })
        .collect();
    Ok(probes
        .into_iter()
        .filter_map(|p| p.join().ok().flatten())
        .collect())
}

/// Points the client in `dir` at `host`.
pub fn write_realmlist(dir: &Path, host: &str) -> io::Result<()> {
    // TBC and WotLK keep one realmlist per locale, vanilla keeps it beside Wow.exe.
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

    for file in files {
        let old = match fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        let mut new = format!("set realmlist {host}\r\n");
        // Keep other settings, such as `set patchlist`.
        for line in old.lines() {
            let mut words = line.split_whitespace().map(str::to_ascii_lowercase);
            let is_realmlist = words.next().as_deref() == Some("set")
                && words.next().as_deref() == Some("realmlist");
            if !is_realmlist {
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

        write_realmlist(&dir, "one").unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("realmlist.wtf")).unwrap(),
            "set realmlist one\r\n"
        );

        let locale = dir.join("Data/enUS");
        fs::create_dir_all(&locale).unwrap();
        let file = locale.join("realmlist.wtf");
        fs::write(&file, "SET realmList old\r\nset patchlist p\r\n").unwrap();
        write_realmlist(&dir, "two").unwrap();
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "set realmlist two\r\nset patchlist p\r\n"
        );

        fs::remove_dir_all(&dir).unwrap();
    }
}
