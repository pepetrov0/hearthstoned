//! Finds a realm's icon: the favicon of the website behind its host name.

use std::fs;
use std::net::IpAddr;
use std::path::Path;
use std::time::Duration;

use gpui::{Image, ImageFormat};
use ureq::ResponseExt;
use url::Url;

use crate::store;

/// How long a website without a usable icon is left alone.
const RETRY: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The icon from `cache`, else from the website, which is then cached. Delete the folder
/// to refresh. `None` if there is no icon we can read.
pub fn fetch(host: &str, cache: &Path) -> Option<Image> {
    let site = site(host)?;
    let file = cache.join(site);
    if let Some(image) = fs::read(&file).ok().and_then(decode) {
        return Some(image);
    }
    if known_missing(&file) {
        return None;
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .into();
    // On an error the website may be down, or this computer offline: try again next time.
    let image = find_icon(&agent, &format!("https://{site}/")).ok()?;
    // Failing to cache only means downloading again next time.
    let _ = store::replace(&file, image.as_ref().map_or(&[][..], |image| &image.bytes));
    image
}

/// The best icon of a website; `None` only if it surely has none we can read.
fn find_icon(agent: &ureq::Agent, website: &str) -> Result<Option<Image>, ureq::Error> {
    let Some((page_url, page)) = download(agent, website)? else {
        return Ok(None);
    };
    let Ok(base) = Url::parse(&page_url) else {
        return Ok(None);
    };
    let mut failed = None;
    for url in candidates(&String::from_utf8_lossy(&page), &base) {
        match download(agent, url.as_str()) {
            Ok(file) => {
                if let Some(image) = file.and_then(|(_, bytes)| decode(bytes)) {
                    return Ok(Some(image));
                }
            }
            Err(e) => failed = Some(e),
        }
    }
    failed.map_or(Ok(None), Err)
}

/// An empty file in the cache marks a website that had no usable icon.
fn known_missing(file: &Path) -> bool {
    fs::metadata(file).is_ok_and(|meta| {
        let age = meta.modified().ok().and_then(|time| time.elapsed().ok());
        meta.len() == 0 && age.is_some_and(|age| age < RETRY)
    })
}

/// The website behind a realm host: login servers such as `logon.x.com` serve no pages,
/// so the first label is stripped. `None` for bare IPs.
fn site(host: &str) -> Option<&str> {
    let host = host.split(':').next().unwrap_or_default();
    if host.parse::<IpAddr>().is_ok() {
        return None;
    }
    // shortcut: does not know public suffixes such as `co.uk`, use the `psl` crate if a
    // realm ever shows the wrong icon.
    match host.split_once('.') {
        Some((_, parent)) if parent.contains('.') => Some(parent),
        _ => Some(host),
    }
}

/// Returns the final URL after redirects, and the body. `None` if the website refuses, or
/// sends more than 1 MiB.
fn download(agent: &ureq::Agent, url: &str) -> Result<Option<(String, Vec<u8>)>, ureq::Error> {
    let fetched = agent.get(url).call().and_then(|mut response| {
        let final_url = response.get_uri().to_string();
        let body = response.body_mut().with_config().limit(1 << 20);
        Ok((final_url, body.read_to_vec()?))
    });
    match fetched {
        Ok(fetched) => Ok(Some(fetched)),
        Err(ureq::Error::StatusCode(400..500) | ureq::Error::BodyExceedsLimit(_)) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Icon URLs of a page, best first, ending with the conventional `/favicon.ico`.
fn candidates(html: &str, base: &Url) -> Vec<Url> {
    // ASCII lowercasing keeps byte offsets, so they are valid in `html` too.
    let lower = html.to_ascii_lowercase();
    let mut icons: Vec<(u32, Url)> = lower
        .match_indices("<link")
        .filter_map(|(start, _)| {
            let tag = &html[start + "<link".len()..];
            let tag = &tag[..tag.find('>')?];
            let rel = attribute(tag, "rel")?.to_ascii_lowercase();
            if !rel
                .split_whitespace()
                .any(|r| r == "icon" || r == "apple-touch-icon")
            {
                return None;
            }
            let href = attribute(tag, "href")?
                .replace("&amp;", "&")
                .replace("&#038;", "&");
            let url = base.join(&href).ok()?;
            let size = attribute(tag, "sizes")
                .and_then(|s| s.split(['x', 'X']).next()?.parse().ok())
                .unwrap_or(0);
            matches!(url.scheme(), "http" | "https").then_some((size, url))
        })
        .collect();
    // The smallest icon that is sharp on a high-DPI tile, otherwise the largest there is.
    icons.sort_by_key(|&(size, _)| (size < 64, if size < 64 { u32::MAX - size } else { size }));
    icons
        .into_iter()
        .map(|(_, url)| url)
        .chain(base.join("/favicon.ico").ok())
        .collect()
}

/// The value of an attribute within the inside of a tag.
fn attribute<'a>(mut tag: &'a str, wanted: &str) -> Option<&'a str> {
    loop {
        tag = tag.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
        if tag.is_empty() {
            return None;
        }
        let end = tag
            .find(|c: char| c.is_whitespace() || c == '=')
            .unwrap_or(tag.len());
        let (name, rest) = tag.split_at(end);
        let rest = rest.trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            tag = rest;
            continue;
        };
        let rest = rest.trim_start();
        let (value, rest) = match rest.chars().next() {
            Some(quote @ ('"' | '\'')) => rest[1..].split_once(quote)?,
            _ => rest.split_at(rest.find(char::is_whitespace).unwrap_or(rest.len())),
        };
        if name.eq_ignore_ascii_case(wanted) {
            return Some(value);
        }
        tag = rest;
    }
}

fn decode(bytes: Vec<u8>) -> Option<Image> {
    let format = match image::guess_format(&bytes).ok()? {
        image::ImageFormat::Png => ImageFormat::Png,
        image::ImageFormat::Jpeg => ImageFormat::Jpeg,
        image::ImageFormat::Gif => ImageFormat::Gif,
        image::ImageFormat::WebP => ImageFormat::Webp,
        image::ImageFormat::Ico => ImageFormat::Ico,
        image::ImageFormat::Bmp => ImageFormat::Bmp,
        _ => return None,
    };
    Some(Image::from_bytes(format, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_site() {
        assert_eq!(site("logon.x.com:3724"), Some("x.com"));
        assert_eq!(site("x.com"), Some("x.com"));
        assert_eq!(site("10.0.0.1:3724"), None);
    }

    #[test]
    fn finds_icons() {
        let base = Url::parse("https://x.com/en/").unwrap();
        let html = r##"<LINK REL="stylesheet" href="a.css">
            <link href=/small.ico rel='shortcut icon' />
            <link rel="icon" sizes="192x192" href="big.png?a=1&#038;b=2">
            <link rel="apple-touch-icon" sizes="76x76" href="//cdn.x.com/mid.png">
            <link rel="mask-icon" href="mask.svg"><link rel="icon" href="data:,">"##;
        let found: Vec<String> = candidates(html, &base).iter().map(Url::to_string).collect();
        assert_eq!(
            found,
            [
                "https://cdn.x.com/mid.png",
                "https://x.com/en/big.png?a=1&b=2",
                "https://x.com/small.ico",
                "https://x.com/favicon.ico",
            ]
        );
    }

    #[test]
    fn tells_no_icon_from_a_lost_connection() {
        use std::io::{Read, Write};

        // Serves a page, then answers the request for its icon with `icon`.
        let find = |icon: &'static str| {
            let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/", server.local_addr().unwrap());
            std::thread::spawn(move || {
                for mut stream in server.incoming().flatten() {
                    let mut request = [0; 4096];
                    let n = stream.read(&mut request).unwrap_or(0);
                    let answer = if request[..n].starts_with(b"GET / ") {
                        "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi"
                    } else {
                        icon
                    };
                    let _ = stream.write_all(answer.as_bytes());
                }
            });
            find_icon(&ureq::Agent::new_with_defaults(), &url)
        };
        let ok = "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nGIF89a";
        assert!(find(ok).unwrap().is_some());
        let missing = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        assert!(find(missing).unwrap().is_none());
        assert!(find("").is_err(), "dropped before the answer");
        assert!(find(&ok[..ok.len() - 3]).is_err(), "dropped halfway");
    }

    #[test]
    fn reads_the_cache() {
        let dir = crate::test_dir("icons");
        // A host that does not exist, so only the cache can answer.
        store::replace(&dir.join("x.invalid"), b"GIF89a").unwrap();
        assert!(fetch("logon.x.invalid", &dir).is_some());
        assert!(!known_missing(&dir.join("x.invalid")));

        // A website without an icon is tried again after a week.
        let missing = dir.join("y.invalid");
        assert!(!known_missing(&missing));
        store::replace(&missing, "").unwrap();
        assert!(known_missing(&missing));
        let file = fs::File::options().write(true).open(&missing).unwrap();
        file.set_modified(std::time::SystemTime::now() - RETRY)
            .unwrap();
        assert!(!known_missing(&missing));
        fs::remove_dir_all(&dir).unwrap();
    }
}
