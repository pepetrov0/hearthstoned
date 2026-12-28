use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use std::{fs, io};

use futures::stream::{self, StreamExt};
use serde::Deserialize;
use smol::Timer;
use smol::future;
use smol::net::TcpStream;

/// Port of the WoW login server.
pub const AUTH_PORT: u16 = 3724;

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
    let config: Config = toml::from_str(text)?;
    let (realms, bad): (Vec<_>, Vec<_>) = config
        .realms
        .into_iter()
        .partition(|r| !r.name.is_empty() && valid_host(&r.host));
    Ok((realms, bad.into_iter().map(|r| r.name).collect()))
}

impl Realm {
    /// Host names ignore case.
    pub fn is_at(&self, host: &str) -> bool {
        self.host.eq_ignore_ascii_case(host)
    }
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

/// Whether something accepts connections at `addr` before the time is up.
async fn connects(addr: SocketAddr, timeout: Duration) -> bool {
    let connect = async { TcpStream::connect(addr).await.is_ok() };
    let give_up = async {
        Timer::after(timeout).await;
        false
    };
    future::or(connect, give_up).await
}

/// Whether the login server behind a realmlist address accepts connections.
pub async fn is_online(host: String) -> bool {
    // The system's name lookup blocks, so it runs on a thread of its own.
    let addrs = smol::unblock(move || {
        let with_port = host
            .rsplit_once(':')
            .and_then(|(name, port)| Some((name, port.parse::<u16>().ok()?)));
        let addrs = match with_port {
            // A bare IPv6 address can look like it ends in a port.
            Some(with_port) if host.parse::<IpAddr>().is_err() => with_port.to_socket_addrs(),
            _ => (host.as_str(), AUTH_PORT).to_socket_addrs(),
        };
        addrs.map(Vec::from_iter).unwrap_or_default()
    })
    .await;
    for addr in addrs {
        if connects(addr, Duration::from_secs(3)).await {
            return true;
        }
    }
    false
}

/// The host's name as the router knows it, if reverse DNS has one.
async fn lan_name(ip: Ipv4Addr) -> String {
    short_name(smol::unblock(move || dns_lookup::lookup_addr(&ip.into()).ok()).await)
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

// Higher overflows the Linux neighbour table on a /16, and servers get missed.
const SCAN_CONNECTIONS: usize = 128;

/// The ranges to scan by default, such as `10.7.0.X`: one around each private address of
/// this computer.
pub fn own_ranges() -> io::Result<String> {
    let ips: Vec<Ipv4Addr> = if_addrs::get_if_addrs()?
        .iter()
        .filter_map(|iface| match iface.ip() {
            IpAddr::V4(ip) => Some(ip),
            IpAddr::V6(_) => None,
        })
        .collect();
    Ok(ranges_around(&ips))
}

fn ranges_around(ips: &[Ipv4Addr]) -> String {
    let ranges: BTreeSet<String> = ips
        .iter()
        .filter(|ip| ip.is_private())
        .map(|ip| {
            let [a, b, c, _] = ip.octets();
            format!("{a}.{b}.{c}.X")
        })
        .collect();
    ranges.into_iter().collect::<Vec<_>>().join(", ")
}

/// The numbers of an address, with `None` for each `X`.
fn octets(range: &str) -> Option<[Option<u8>; 4]> {
    let octets: Option<Vec<_>> = range
        .split('.')
        .map(|octet| match octet {
            "x" | "X" => Some(None),
            _ => octet.parse().ok().map(Some),
        })
        .collect();
    octets?.try_into().ok()
}

/// The addresses in a list of ranges such as `10.7.1.X, 10.7.2.X`.
pub fn targets(ranges: &str) -> Result<Vec<Ipv4Addr>, String> {
    let mut targets = BTreeSet::new();
    for range in ranges
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|range| !range.is_empty())
    {
        let Some([Some(a), Some(b), c, d]) = octets(range) else {
            return Err(format!(
                "Cannot use “{range}”. Write it like 10.7.1.X; only the last two numbers can be X."
            ));
        };
        // Never port scan the internet.
        if !Ipv4Addr::new(a, b, 0, 0).is_private() {
            return Err(format!(
                "Cannot use “{range}”. Local addresses start with 10, 172.16 to 172.31, or 192.168."
            ));
        }
        for c in c.map_or(0..=255, |c| c..=c) {
            // 0 and 255 are not machines.
            targets.extend(
                d.map_or(1..=254, |d| d..=d)
                    .map(|d| Ipv4Addr::new(a, b, c, d)),
            );
        }
    }
    Ok(targets.into_iter().collect())
}

/// Finds the machines that accept connections on the login port, until `cancel` is set.
pub async fn scan_lan(targets: Vec<Ipv4Addr>, cancel: &AtomicBool) -> Vec<Realm> {
    let probe = async |ip: Ipv4Addr| {
        let addr = SocketAddr::from((ip, AUTH_PORT));
        if cancel.load(Ordering::Relaxed) || !connects(addr, Duration::from_millis(700)).await {
            return None;
        }
        Some(Realm {
            name: lan_name(ip).await,
            host: ip.to_string(),
            version: None,
            lan: true,
        })
    };
    stream::iter(targets)
        .map(probe)
        .buffer_unordered(SCAN_CONNECTIONS)
        .filter_map(async |found| found)
        .collect()
        .await
}

/// The entries of `dir` with this name in any case, as the game's files are spelled in
/// different ways. More than one only on Linux.
fn named(dir: &Path, name: &str) -> io::Result<Vec<PathBuf>> {
    match fs::read_dir(dir) {
        Ok(entries) => Ok(entries
            .flatten()
            .filter(|e| e.file_name().eq_ignore_ascii_case(name))
            .map(|e| e.path())
            .collect()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// Whether `dir` holds the game.
pub fn has_game(dir: &Path) -> bool {
    named(dir, "Wow.exe").is_ok_and(|found| found.iter().any(|p| p.is_file()))
}

/// The client's realmlist files. TBC and WotLK keep one per locale, vanilla keeps it
/// beside Wow.exe.
fn realmlist_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    const NAME: &str = "realmlist.wtf";
    let mut files = Vec::new();
    for data in named(dir, "Data")? {
        for locale in fs::read_dir(data)?.flatten() {
            // Most entries are the game's archives, not folders.
            files.extend(named(&locale.path(), NAME).unwrap_or_default());
        }
    }
    files.retain(|p| p.is_file());
    if files.is_empty() {
        files = named(dir, NAME)?;
    }
    if files.is_empty() {
        files.push(dir.join(NAME));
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
    let bytes = fs::read(realmlist_files(dir).ok()?.first()?).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    // The client runs the file from top to bottom, so the last one counts.
    let host = text.lines().filter_map(realmlist_host).next_back()?;
    (!host.is_empty()).then(|| host.to_owned())
}

/// Points the client in `dir` at `host`.
pub fn write_realmlist(dir: &Path, host: &str) -> io::Result<()> {
    for file in realmlist_files(dir)? {
        let old = match fs::read(&file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            result => result?,
        };
        let mut new = format!("set realmlist {host}\r\n").into_bytes();
        // Keep other settings, such as `set patchlist`, as bytes: not every file is UTF-8.
        for line in old.split_inclusive(|&b| b == b'\n') {
            let line = line.strip_suffix(b"\n").unwrap_or(line);
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if realmlist_host(&String::from_utf8_lossy(line)).is_none() {
                new.extend_from_slice(line);
                new.extend_from_slice(b"\r\n");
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
        assert!(parse("\u{feff}realm = []").is_ok(), "Notepad adds a BOM");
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
        let ips = [
            Ipv4Addr::new(10, 7, 0, 169),
            Ipv4Addr::new(8, 8, 8, 8),
            Ipv4Addr::new(192, 168, 1, 2),
        ];
        assert_eq!(ranges_around(&ips), "10.7.0.X, 192.168.1.X");

        let count = |ranges| targets(ranges).unwrap().len();
        assert_eq!(count(""), 0);
        assert_eq!(count("10.7.1.X, 10.7.2.x"), 508);
        assert_eq!(count("10.7.1.X 10.7.1.X,"), 254);
        assert_eq!(count("10.7.X.X"), 256 * 254);
        assert_eq!(targets("10.7.1.5").unwrap(), [Ipv4Addr::new(10, 7, 1, 5)]);
        for bad in [
            "10.7.1",
            "10.X.X.X",
            "10.7.1.256",
            "8.8.8.X",
            "10.7.1.X.X",
            "a",
        ] {
            assert!(targets(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn checks_online() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let host = server.local_addr().unwrap().to_string();
        assert!(smol::block_on(is_online(host.clone())));
        drop(server);
        assert!(!smol::block_on(is_online(host)));
    }

    #[test]
    fn scans_until_cancelled() {
        // Skipped if a login server, or anything else, already has the port.
        let Ok(_server) = std::net::TcpListener::bind(("127.0.0.1", AUTH_PORT)) else {
            return;
        };
        let scan = |cancelled| {
            let cancel = AtomicBool::new(cancelled);
            smol::block_on(scan_lan(vec![Ipv4Addr::LOCALHOST], &cancel))
        };
        assert_eq!(scan(false)[0].host, "127.0.0.1");
        assert!(scan(true).is_empty());
    }

    #[test]
    fn finds_the_game_in_any_case() {
        let dir = crate::test_dir("game");
        assert!(!has_game(&dir));
        fs::create_dir(dir.join("wow.exe")).unwrap();
        assert!(!has_game(&dir), "a folder is not the game");
        fs::remove_dir(dir.join("wow.exe")).unwrap();
        fs::write(dir.join("WoW.exe"), "").unwrap();
        assert!(has_game(&dir));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writes_realmlist() {
        let dir = crate::test_dir("realmlist");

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

        // Older clients' files can hold text in another encoding, which is kept as it is.
        fs::write(&file, b"# \xf1\xe5\r\nset realmlist old\r\n").unwrap();
        assert_eq!(read_realmlist(&dir).as_deref(), Some("old"));
        write_realmlist(&dir, "new").unwrap();
        assert_eq!(
            fs::read(&file).unwrap(),
            b"set realmlist new\r\n# \xf1\xe5\r\n"
        );
        fs::remove_dir_all(&dir).unwrap();

        // An existing file is used whatever its case, and gets no second one beside it.
        for (folder, name) in [("data/enUS", "RealmList.wtf"), (".", "REALMLIST.WTF")] {
            let dir = crate::test_dir("realmlist-case");
            let folder = dir.join(folder);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join(name), "set realmlist old").unwrap();
            assert_eq!(read_realmlist(&dir).as_deref(), Some("old"));
            write_realmlist(&dir, "new").unwrap();
            assert_eq!(read_realmlist(&dir).as_deref(), Some("new"));
            assert_eq!(realmlist_files(&dir).unwrap(), [folder.join(name)]);
            fs::remove_dir_all(&dir).unwrap();
        }
    }
}
