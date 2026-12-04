//! URL checks for media fetched over the network: the scheme, the host's addresses, and a display title.
//!
//! Only `http` and `https` are accepted. A host that resolves to a private, loopback, link-local or otherwise
//! non-public address is refused unless the user typed that URL themselves ([`Access::Typed`]); a redirect or a
//! playlist entry never gets that exemption, so a public page cannot point the player at the local network.
//! Known gap (first slice): the address is checked at resolve time, and ureq resolves again when it connects, so a
//! DNS answer that changes in between (rebinding) is not caught yet.
use crate::NetError;
use std::net::{IpAddr, ToSocketAddrs};

/// Who supplied a URL, which decides whether local addresses are allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// The user typed or pasted it: local and private addresses are allowed (their own NAS, a dev server).
    Typed,
    /// It came from elsewhere (a redirect, a playlist entry): public addresses only.
    Public,
}

/// A URL that passed [`check`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    /// The URL as given (trimmed).
    pub url: String,
    /// `true` for plain `http`: the UI shows a "not secure" note.
    pub insecure: bool,
}

/// Split `url` into scheme, host and port. The host keeps no brackets.
fn parts(url: &str) -> Result<(String, String, u16), NetError> {
    let (scheme, rest) = url.split_once("://").ok_or_else(|| NetError::BadUrl(url.to_string()))?;
    let scheme = scheme.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "http" => 80,
        "https" => 443,
        _ => return Err(NetError::Scheme(scheme)),
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        // Credentials in a media URL are refused: they would be stored and shown with it.
        return Err(NetError::BadUrl(url.to_string()));
    }
    let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
        let (h, tail) = v6.split_once(']').ok_or_else(|| NetError::BadUrl(url.to_string()))?;
        (h.to_string(), tail.strip_prefix(':').map(str::to_string))
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), Some(p.to_string())),
            None => (authority.to_string(), None),
        }
    };
    if host.is_empty() {
        return Err(NetError::BadUrl(url.to_string()));
    }
    let port = match port {
        Some(p) => p.parse().map_err(|_| NetError::BadUrl(url.to_string()))?,
        None => default_port,
    };
    Ok((scheme, host, port))
}

/// Whether `ip` is a public unicast address.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            !(a.is_private()
                || a.is_loopback()
                || a.is_link_local()
                || a.is_unspecified()
                || a.is_broadcast()
                || a.is_multicast()
                || a.is_documentation()
                || o[0] == 0
                || (o[0] == 100 && (o[1] & 0xc0) == 64) // 100.64/10, carrier-grade NAT
                || o[0] >= 240)
        }
        IpAddr::V6(a) => {
            if let Some(v4) = a.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            let s = a.segments();
            !(a.is_loopback()
                || a.is_unspecified()
                || a.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00 // unique local
                || (s[0] & 0xffc0) == 0xfe80) // link local
        }
    }
}

/// Check `url` for the player: scheme, and (for [`Access::Public`]) that every address the host resolves to is public.
pub fn check(url: &str, access: Access) -> Result<Checked, NetError> {
    let url = url.trim();
    let (scheme, host, port) = parts(url)?;
    if access == Access::Public {
        let addrs: Vec<_> = (host.as_str(), port)
            .to_socket_addrs()
            .map_err(|e| NetError::Io(format!("cannot resolve {host}: {e}")))?
            .collect();
        if addrs.is_empty() || addrs.iter().any(|a| !is_public(a.ip())) {
            return Err(NetError::Private(host));
        }
    }
    Ok(Checked { url: url.to_string(), insecure: scheme == "http" })
}

/// A display title from the URL's file name, percent-decoded, without the extension; the host when there is none.
pub fn title_from_url(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let path = rest.split(['?', '#']).next().unwrap_or("");
    let (host, path) = path.split_once('/').unwrap_or((path, ""));
    let file = path.rsplit('/').find(|s| !s.is_empty()).unwrap_or("");
    let file = percent_decode(file);
    let stem = match file.rsplit_once('.') {
        Some((s, _)) if !s.is_empty() => s.to_string(),
        _ => file,
    };
    if stem.trim().is_empty() { host.to_string() } else { stem }
}

/// Decode `%XX` escapes (invalid UTF-8 is replaced).
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() && b[i + 1].is_ascii_hexdigit() && b[i + 2].is_ascii_hexdigit() {
            let hex = |c: u8| (c as char).to_digit(16).unwrap_or(0) as u8;
            out.push(hex(b[i + 1]) << 4 | hex(b[i + 2]));
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemes() {
        assert!(matches!(check("ftp://example.com/a.mp3", Access::Typed), Err(NetError::Scheme(_))));
        assert!(matches!(check("file:///etc/passwd", Access::Typed), Err(NetError::Scheme(_))));
        assert!(check("http://127.0.0.1:8/a.mp3", Access::Typed).unwrap().insecure);
        assert!(!check("HTTPS://127.0.0.1/a.mp3", Access::Typed).unwrap().insecure);
        assert!(matches!(check("https://u:p@example.com/a", Access::Typed), Err(NetError::BadUrl(_))));
        assert!(matches!(check("https:///a", Access::Typed), Err(NetError::BadUrl(_))));
    }

    #[test]
    fn local_addresses_need_typing() {
        for u in [
            "http://127.0.0.1/a",
            "http://10.1.2.3/a",
            "http://[::1]:8080/a",
            "http://192.168.0.5/a",
            "http://169.254.1.1/a",
        ] {
            assert!(matches!(check(u, Access::Public), Err(NetError::Private(_))), "{u}");
            assert!(check(u, Access::Typed).is_ok(), "{u}");
        }
        assert!(is_public("93.184.216.34".parse().unwrap()));
        assert!(!is_public("100.64.0.1".parse().unwrap()));
        assert!(!is_public("::ffff:127.0.0.1".parse().unwrap()));
    }

    #[test]
    fn titles() {
        assert_eq!(title_from_url("https://x.org/music/My%20Song.mp3?x=1"), "My Song");
        assert_eq!(title_from_url("https://x.org/"), "x.org");
        assert_eq!(title_from_url("https://x.org/dir/.hidden"), ".hidden");
        assert_eq!(title_from_url("https://x.org/a%2"), "a%2");
    }
}
