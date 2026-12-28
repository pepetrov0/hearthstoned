//! Finds a realm's icon: the favicon of the website behind its host name.

use std::fs;
use std::net::IpAddr;
use std::path::Path;
use std::time::Duration;

use gpui::{Image, ImageFormat};
use ureq::ResponseExt;
use url::Url;

/// The icon from `cache`, else from the website, which is then cached. Delete the folder
/// to refresh. `None` if there is no icon we can read.
pub fn fetch(host: &str, cache: &Path) -> Option<Image> {
    let site = site(host)?;
    let file = cache.join(site);
    if let Some(image) = fs::read(&file).ok().and_then(decode) {
        return Some(image);
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .into();
    let (page_url, page) = download(&agent, &format!("https://{site}/"))?;
    let base = Url::parse(&page_url).ok()?;
    candidates(&String::from_utf8_lossy(&page), &base)
        .iter()
        .find_map(|url| decode(download(&agent, url.as_str())?.1))
        .inspect(|image| store(&file, &image.bytes))
}

/// Failing to cache only means downloading again next time, so errors are ignored.
fn store(file: &Path, bytes: &[u8]) {
    // Renamed into place so that an interrupted write never leaves half an icon.
    let partial = file.with_added_extension("partial");
    if let Some(dir) = file.parent()
        && fs::create_dir_all(dir).is_ok()
        && fs::write(&partial, bytes).is_ok()
    {
        let _ = fs::rename(partial, file);
    }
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

/// Returns the final URL after redirects, and at most 1 MiB of body.
fn download(agent: &ureq::Agent, url: &str) -> Option<(String, Vec<u8>)> {
    let mut response = agent.get(url).call().ok()?;
    let final_url = response.get_uri().to_string();
    let body = response
        .body_mut()
        .with_config()
        .limit(1 << 20)
        .read_to_vec()
        .ok()?;
    Some((final_url, body))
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
    fn reads_the_cache() {
        let dir = std::env::temp_dir().join(format!("hearthstoned-icons-{}", std::process::id()));
        // A host that does not exist, so only the cache can answer.
        store(&dir.join("x.invalid"), b"GIF89a");
        assert!(fetch("logon.x.invalid", &dir).is_some());
        fs::remove_dir_all(&dir).unwrap();
    }
}
