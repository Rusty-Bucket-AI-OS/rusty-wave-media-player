//! M3U and PLS playlists fetched over HTTP: the entries become queue items with their titles.
//!
//! Entry URLs are resolved against the playlist's URL and must be http or https; entries are opened later with
//! [`Access::Public`], so a playlist can't point the player at the local network. HLS (`#EXT-X-` tags) is not a
//! plain list and is refused here.
use crate::{Access, NetError, check, get, join, title_from_url};
use std::io::Read;

/// The largest playlist read (1 MiB).
pub const MAX_PLAYLIST: u64 = 1 << 20;
/// The most entries kept from one playlist.
pub const MAX_ENTRIES: usize = 10_000;

/// One playlist entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Absolute http(s) URL.
    pub url: String,
    /// Title from the list (`#EXTINF`, `TitleN`), else the file name.
    pub title: String,
}

/// Whether `url` looks like a playlist by its extension.
pub fn is_playlist_url(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    path.ends_with(".m3u") || path.ends_with(".m3u8") || path.ends_with(".pls")
}

/// Fetch and parse the playlist at `url`.
pub fn fetch(agent: &ureq::Agent, url: &str, access: Access) -> Result<Vec<Entry>, NetError> {
    let (final_url, len, s) = get(agent, url, access, 0)?;
    if len.is_some_and(|l| l > MAX_PLAYLIST) {
        return Err(NetError::TooLarge);
    }
    let mut bytes = Vec::new();
    s.body.take(MAX_PLAYLIST + 1).read_to_end(&mut bytes).map_err(|e| NetError::Io(e.to_string()))?;
    if bytes.len() as u64 > MAX_PLAYLIST {
        return Err(NetError::TooLarge);
    }
    parse(&final_url, &String::from_utf8_lossy(&bytes))
}

/// Parse M3U or PLS `text` downloaded from `base`.
pub fn parse(base: &str, text: &str) -> Result<Vec<Entry>, NetError> {
    let text = text.trim_start_matches('\u{feff}');
    if text.contains("#EXT-X-") {
        return Err(NetError::BadUrl("an HLS stream, not supported yet".into()));
    }
    let mut out = Vec::new();
    let push = |loc: &str, title: Option<String>, out: &mut Vec<Entry>| {
        let url = join(base, loc.trim());
        if out.len() < MAX_ENTRIES && check(&url, Access::Typed).is_ok() {
            let title = title.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| title_from_url(&url));
            out.push(Entry { url, title });
        }
    };
    if text.trim_start().to_ascii_lowercase().starts_with("[playlist]") {
        let mut files: Vec<(u32, String)> = Vec::new();
        let mut titles: Vec<(u32, String)> = Vec::new();
        for line in text.lines() {
            let Some((k, v)) = line.trim().split_once('=') else { continue };
            let k = k.trim().to_ascii_lowercase();
            if let Some(n) = k.strip_prefix("file").and_then(|n| n.parse().ok()) {
                files.push((n, v.trim().to_string()));
            } else if let Some(n) = k.strip_prefix("title").and_then(|n| n.parse().ok()) {
                titles.push((n, v.trim().to_string()));
            }
        }
        files.sort_by_key(|f| f.0);
        for (n, f) in files {
            let t = titles.iter().find(|t| t.0 == n).map(|t| t.1.clone());
            push(&f, t, &mut out);
        }
    } else {
        let mut title = None;
        for line in text.lines().map(str::trim) {
            if let Some(info) = line.strip_prefix("#EXTINF:") {
                title = info.split_once(',').map(|(_, t)| t.trim().to_string());
            } else if !line.is_empty() && !line.starts_with('#') {
                push(line, title.take(), &mut out);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m3u_and_pls() {
        let m = parse(
            "http://h/list/a.m3u",
            "#EXTM3U\n#EXTINF:12,Song One\none.mp3\n\nhttps://x.org/Two.ogg\nftp://no/x.mp3\n",
        )
        .unwrap();
        assert_eq!(
            m,
            vec![
                Entry { url: "http://h/list/one.mp3".into(), title: "Song One".into() },
                Entry { url: "https://x.org/Two.ogg".into(), title: "Two".into() },
            ]
        );
        let p = parse(
            "http://h/r.pls",
            "[playlist]\nFile2=/b.mp3\nFile1=http://s/a.aac\nTitle1=Radio A\nNumberOfEntries=2\n",
        )
        .unwrap();
        assert_eq!(p[0], Entry { url: "http://s/a.aac".into(), title: "Radio A".into() });
        assert_eq!(p[1].url, "http://h/b.mp3");
        assert!(parse("http://h/x.m3u8", "#EXTM3U\n#EXT-X-TARGETDURATION:6\nseg.ts\n").is_err());
        assert!(is_playlist_url("http://h/a.PLS?x=1") && !is_playlist_url("http://h/a.mp3"));
    }
}
