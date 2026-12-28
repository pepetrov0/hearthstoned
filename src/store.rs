//! What the app remembers: the realms in `realms.toml`, and its own notes about them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::{fs, io};

use serde::{Deserialize, Serialize};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};

use crate::realm::{self, Realm};

const CONFIG: &str = "realms.toml";
/// Holds the state and the downloaded icons.
pub const FOLDER: &str = ".hearthstoned";
pub const STATE: &str = ".hearthstoned/state.toml";

/// How long a realm may be unreachable before it is removed, in seconds.
const EXPIRY: u64 = 7 * 24 * 60 * 60;

/// Whether to look for servers.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Scan {
    Off,
    // The names in state files from before the addresses could be chosen.
    #[serde(alias = "local", alias = "wide")]
    On,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct State {
    /// `None` until the user has said whether to scan.
    pub scan: Option<Scan>,
    /// The addresses to scan, as the user wrote them; empty for this computer's network.
    pub scan_ranges: String,
    /// Removed by the user, so the scan must not add them again.
    pub hidden: BTreeSet<String>,
    /// When each unreachable host first failed to answer, in Unix time.
    offline_since: BTreeMap<String, u64>,
}

impl State {
    /// `dir` is the folder of the game, here and below.
    pub fn load(dir: &Path) -> Self {
        fs::read_to_string(dir.join(STATE))
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        replace(
            &dir.join(STATE),
            toml::to_string(self).map_err(io::Error::other)?,
        )
    }

    pub fn seen(&mut self, host: &str) {
        self.offline_since.remove(host);
    }

    /// Drops notes on realms that were deleted by hand, so a re-added one starts afresh.
    pub fn forget_unlisted(&mut self, hosts: &[String]) {
        self.offline_since.retain(|host, _| hosts.contains(host));
    }

    /// Records the results of a check and returns the hosts to remove.
    pub fn expired(&mut self, results: &[(String, bool)], now: u64) -> Vec<String> {
        // If nothing answers, the problem is most likely this computer's connection.
        let connected = results.iter().any(|(_, online)| *online);
        let mut expired = Vec::new();
        for (host, online) in results {
            if *online {
                self.seen(host);
                continue;
            }
            let since = *self.offline_since.entry(host.clone()).or_insert(now);
            if connected && now.saturating_sub(since) > EXPIRY {
                self.offline_since.remove(host);
                expired.push(host.clone());
            }
        }
        expired
    }
}

/// Writes through a temporary file, so that a failure never leaves half a file.
pub fn replace(file: &Path, contents: impl AsRef<[u8]>) -> io::Result<()> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let partial = file.with_added_extension("partial");
    fs::write(&partial, contents)?;
    fs::rename(partial, file)
}

/// The text of a file, empty if there is no such file yet.
pub fn read_or_empty(file: &Path) -> io::Result<String> {
    match fs::read_to_string(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        result => result,
    }
}

/// Returns the usable realms and the names of the invalid ones.
pub fn load_realms(dir: &Path) -> Result<(Vec<Realm>, Vec<String>), String> {
    // A new install has no file yet; adding or finding a realm creates it.
    let text = read_or_empty(&dir.join(CONFIG)).map_err(|e| e.to_string())?;
    realm::parse(&text).map_err(|e| e.to_string())
}

/// Applies `change` to the realm tables, keeping the user's comments and layout.
fn modify(
    dir: &Path,
    change: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
) -> Result<(), String> {
    let file = dir.join(CONFIG);
    let text = read_or_empty(&file).map_err(|e| format!("Cannot read realms.toml: {e}"))?;
    // Never write to a file we cannot understand.
    let invalid = |e: &dyn std::fmt::Display| format!("Fix realms.toml first: {e}");
    realm::parse(&text).map_err(|e| invalid(&e))?;
    let mut document: DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| invalid(&e))?;
    change(&mut document)?;
    let text = document.to_string();
    realm::parse(&text).map_err(|e| invalid(&e))?;
    replace(&file, text).map_err(|e| format!("Cannot save realms.toml: {e}"))
}

fn tables(document: &mut DocumentMut) -> Result<&mut ArrayOfTables, String> {
    document
        .entry("realm")
        .or_insert(Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .ok_or_else(|| "Use [[realm]] sections in realms.toml to edit realms here.".into())
}

fn is_host(table: &Table, host: &str) -> bool {
    table
        .get("host")
        .and_then(Item::as_str)
        .is_some_and(|h| h.eq_ignore_ascii_case(host))
}

/// Adds a realm, or changes the one whose host is `old`.
pub fn save_realm(
    dir: &Path,
    old: Option<&str>,
    name: &str,
    host: &str,
    version: &str,
    mut lan: bool,
) -> Result<Realm, String> {
    let (name, host, version) = (name.trim(), host.trim(), version.trim());
    if name.is_empty() {
        return Err("Enter a name.".into());
    }
    if !realm::valid_host(host) {
        return Err("Enter an address: an IP or hostname, without spaces or `http://`.".into());
    }
    modify(dir, |document| {
        let comment = document.trailing().as_str().unwrap_or_default().to_owned();
        let realms = tables(document)?;
        let moved = old.is_none_or(|old| !old.eq_ignore_ascii_case(host));
        if moved && realms.iter().any(|t| is_host(t, host)) {
            return Err(format!("{host} is already in the list."));
        }
        let fill = |table: &mut Table| {
            table["name"] = value(name);
            table["host"] = value(host);
            if version.is_empty() {
                table.remove("version");
            } else {
                table["version"] = value(version);
            }
        };
        match old {
            Some(old) => {
                let table = realms
                    .iter_mut()
                    .find(|t| is_host(t, old))
                    .ok_or("This realm is no longer in realms.toml.")?;
                fill(table);
                lan = table.get("lan").and_then(Item::as_bool).unwrap_or(false);
            }
            None => {
                let mut table = Table::new();
                fill(&mut table);
                if lan {
                    table["lan"] = value(true);
                }
                // A file holding only comments keeps them above its first realm.
                let first = realms.is_empty();
                if !first {
                    table.decor_mut().set_prefix("\n");
                } else if !comment.is_empty() {
                    table.decor_mut().set_prefix(format!("{comment}\n"));
                }
                realms.push(table);
                if first {
                    document.set_trailing("");
                }
            }
        }
        Ok(())
    })?;
    Ok(Realm {
        name: name.into(),
        host: host.into(),
        version: (!version.is_empty()).then(|| version.into()),
        lan,
    })
}

pub fn remove_realm(dir: &Path, host: &str) -> Result<(), String> {
    modify(dir, |document| {
        let realms = tables(document)?;
        // The comment above the first realm is usually the header of the file.
        let header = realms
            .get(0)
            .filter(|t| is_host(t, host))
            .and_then(|t| t.decor().prefix()?.as_str().map(str::to_owned));
        realms.retain(|t| !is_host(t, host));
        if let Some(header) = header {
            match realms.get_mut(0) {
                Some(next) => next.decor_mut().set_prefix(header),
                None => document.set_trailing(header),
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_realms() {
        let dir = crate::test_dir("store");
        let file = dir.join(CONFIG);
        let read = || fs::read_to_string(&file).unwrap();
        let names = || -> Vec<String> {
            let (realms, _) = realm::parse(&read()).unwrap();
            realms.into_iter().map(|r| r.name).collect()
        };
        fs::write(&file, "\u{feff}# header\n").unwrap();

        save_realm(
            &dir,
            None,
            " My \"own\" \\ realm ",
            "a.org",
            " 1.12 ",
            false,
        )
        .unwrap();
        save_realm(&dir, None, "b", "10.0.0.5", "", true).unwrap();
        assert!(read().starts_with("# header\n"));
        assert_eq!(names(), ["My \"own\" \\ realm", "b"]);

        assert!(save_realm(&dir, None, "c", "A.ORG", "", false).is_err());
        assert!(save_realm(&dir, None, "", "c.org", "", false).is_err());
        assert!(save_realm(&dir, None, "c", "http://c.org", "", false).is_err());
        assert!(save_realm(&dir, Some("a.org"), "c", "10.0.0.5", "", false).is_err());

        let renamed = save_realm(&dir, Some("10.0.0.5"), "B", "10.0.0.6", "3.3.5a", false).unwrap();
        assert!(renamed.lan, "an edit keeps the LAN mark");
        assert_eq!(renamed.version.as_deref(), Some("3.3.5a"));
        assert!(read().contains("version = \"1.12\""));
        assert_eq!(names(), ["My \"own\" \\ realm", "B"]);

        remove_realm(&dir, "a.org").unwrap();
        assert!(read().starts_with("# header\n"));
        assert_eq!(names(), ["B"]);
        remove_realm(&dir, "10.0.0.6").unwrap();
        assert!(read().contains("# header"));
        assert!(names().is_empty());

        fs::write(&file, "broken [").unwrap();
        assert!(save_realm(&dir, None, "c", "c.org", "", false).is_err());
        assert!(remove_realm(&dir, "c.org").is_err());
        assert_eq!(read(), "broken [");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_older_state() {
        for (old, scan) in [("off", Scan::Off), ("local", Scan::On), ("wide", Scan::On)] {
            let text = format!("scan = \"{old}\"\nhidden = [\"a.org\"]");
            let state: State = toml::from_str(&text).unwrap();
            assert_eq!(state.scan, Some(scan));
            assert!(state.hidden.contains("a.org"));
        }
    }

    #[test]
    fn expires_after_a_week_offline() {
        let results = |up: bool| [("up".to_owned(), true), ("x".to_owned(), up)];
        let mut state = State::default();
        assert!(state.expired(&results(false), 0).is_empty());
        assert!(state.expired(&results(false), EXPIRY).is_empty());
        // Alone, with nothing reachable, it stays.
        assert!(state.expired(&[("x".into(), false)], EXPIRY + 1).is_empty());
        assert_eq!(state.expired(&results(false), EXPIRY + 1), ["x"]);
        // Answering once restarts the week.
        state.expired(&results(false), 0);
        state.expired(&results(true), 1);
        assert!(state.expired(&results(false), EXPIRY + 2).is_empty());
    }
}
