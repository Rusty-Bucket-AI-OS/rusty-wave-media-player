//! A seekable HTTP(S) media source for the desktop hosts: the "source over HTTP" of the v1.1 media-server plan
//! (`docs/planning/v1.1-media-server.md`, `rvp-netsource`) and the first slice of Web mode (`docs/planning/web-mode.md`).
//!
//! [`HttpSource`] implements [`rvp_host::Source`] with HTTP range requests. Reads go through a read-ahead window
//! ([`READ_AHEAD`] bytes per refill), a forward read that lands a little past the open response skips ahead on it
//! instead of reconnecting, and a dropped connection is reopened at the same offset up to [`RECONNECTS`] times.
//! Redirects are followed by hand ([`MAX_REDIRECTS`]) so every hop is checked with [`url::check`]; sizes over
//! [`MAX_SIZE`] are refused. Blocking I/O: call it from the player's worker, never from a UI thread.
use std::io::Read;
use std::time::Duration;

pub mod playlist;
pub mod url;
pub mod worker;

pub use url::{Access, Checked, check, title_from_url};

/// Bytes fetched per read-ahead refill.
pub const READ_AHEAD: usize = 256 * 1024;
/// A forward jump up to this many bytes past the open response is read through rather than reconnecting.
pub const SKIP_LIMIT: u64 = 512 * 1024;
/// Reopen attempts after a dropped connection, per read.
pub const RECONNECTS: u32 = 3;
/// Redirect hops followed on open.
pub const MAX_REDIRECTS: u32 = 5;
/// The largest media file accepted (64 GiB).
pub const MAX_SIZE: u64 = 64 << 30;
/// Connect timeout.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Timeout for the response head and for each body read.
pub const RECV_TIMEOUT: Duration = Duration::from_secs(20);

/// Why a URL can't be opened or read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetError {
    /// Not a URL we can parse (or one with credentials in it).
    BadUrl(String),
    /// A scheme other than http and https.
    Scheme(String),
    /// The host is on a private or local network and the user did not type the URL.
    Private(String),
    /// More than [`MAX_REDIRECTS`] redirects, or one without a usable `Location`.
    Redirects,
    /// The server answered with this status.
    Status(u16),
    /// Larger than [`MAX_SIZE`].
    TooLarge,
    /// The connection failed (after reconnect attempts).
    Io(String),
}

impl core::fmt::Display for NetError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            NetError::BadUrl(u) => write!(f, "not a usable address: {u}"),
            NetError::Scheme(s) => write!(f, "Rusty Wave only opens http and https addresses, not {s}"),
            NetError::Private(h) => {
                write!(f, "{h} is on a private or local network; type the address to open it")
            }
            NetError::Redirects => write!(f, "too many redirects"),
            NetError::Status(c) => write!(f, "the server answered {c}"),
            NetError::TooLarge => write!(f, "the file is too large"),
            NetError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl From<NetError> for rvp_host::HostError {
    fn from(e: NetError) -> Self {
        rvp_host::HostError(e.to_string())
    }
}

/// A client with the timeouts and the no-automatic-redirect policy this crate relies on.
pub fn agent(user_agent: &str) -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(user_agent)
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(RECV_TIMEOUT))
        .timeout_recv_body(Some(RECV_TIMEOUT))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into()
}

/// Resolve a `Location` header against `base`.
fn join(base: &str, loc: &str) -> String {
    if loc.contains("://") {
        return loc.to_string();
    }
    let (scheme, rest) = base.split_once("://").unwrap_or(("http", base));
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if let Some(abs) = loc.strip_prefix("//") {
        format!("{scheme}://{abs}")
    } else if loc.starts_with('/') {
        format!("{scheme}://{host}{loc}")
    } else {
        let path = rest.split(['?', '#']).next().unwrap_or("");
        let dir = path.rsplit_once('/').map_or(host, |(d, _)| d);
        format!("{scheme}://{dir}/{loc}")
    }
}

/// An open response: where its body starts and the reader on it.
struct Stream {
    pos: u64,
    body: Box<dyn Read + Send>,
}

/// GET `url` from `offset`, following and checking redirects. Returns the final URL, the total length if known,
/// and the body positioned at `offset` (`None` body position means the server ignored the range and sent from 0).
fn get(
    agent: &ureq::Agent,
    url: &str,
    access: Access,
    offset: u64,
) -> Result<(String, Option<u64>, Stream), NetError> {
    let mut url = check(url, access)?.url;
    for _ in 0..=MAX_REDIRECTS {
        let mut req = agent.get(&url);
        if offset > 0 {
            req = req.header("Range", &format!("bytes={offset}-"));
        }
        let resp = req.call().map_err(|e| NetError::Io(format!("cannot reach {url}: {e}")))?;
        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            let loc =
                resp.headers().get("location").and_then(|v| v.to_str().ok()).ok_or(NetError::Redirects)?;
            url = check(&join(&url, loc), Access::Public)?.url;
            continue;
        }
        let (start, total) = match status {
            206 => {
                let cr = resp.headers().get("content-range").and_then(|v| v.to_str().ok()).unwrap_or("");
                let start =
                    cr.strip_prefix("bytes ").and_then(|r| r.split('-').next()).and_then(|s| s.parse().ok());
                let total = cr.rsplit_once('/').and_then(|(_, t)| t.parse().ok());
                (start.unwrap_or(offset), total)
            }
            200 => (0, resp.body().content_length()),
            416 => return Ok((url, None, Stream { pos: offset, body: Box::new(std::io::empty()) })),
            c => return Err(NetError::Status(c)),
        };
        if total.is_some_and(|t| t > MAX_SIZE) {
            return Err(NetError::TooLarge);
        }
        let body = resp.into_body().into_with_config().limit(MAX_SIZE).reader();
        return Ok((url, total, Stream { pos: start, body: Box::new(body) }));
    }
    Err(NetError::Redirects)
}

/// A media file over HTTP(S), read with ranges.
pub struct HttpSource {
    agent: ureq::Agent,
    /// The URL after redirects.
    url: String,
    len: Option<u64>,
    name: String,
    insecure: bool,
    stream: Option<Stream>,
    /// Read-ahead window: bytes starting at `win_pos`.
    win: Vec<u8>,
    win_pos: u64,
}

impl HttpSource {
    /// Open `url` (supplied as `access` says) and read its length.
    pub fn open(agent: ureq::Agent, url: &str, access: Access) -> Result<Self, NetError> {
        let checked = check(url, access)?;
        let (final_url, len, stream) = get(&agent, &checked.url, access, 0)?;
        Ok(Self {
            agent,
            insecure: final_url.starts_with("http://"),
            name: title_from_url(&final_url),
            url: final_url,
            len,
            stream: Some(stream),
            win: Vec::new(),
            win_pos: 0,
        })
    }

    /// The URL after redirects.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// `true` when the media comes over plain http (the UI shows "not secure").
    pub fn insecure(&self) -> bool {
        self.insecure
    }

    /// Make the open response start at `offset`: read through a short forward gap, else reconnect with a range.
    fn position(&mut self, offset: u64) -> Result<(), NetError> {
        if let Some(s) = &mut self.stream
            && offset >= s.pos
            && offset - s.pos <= SKIP_LIMIT
        {
            let gap = offset - s.pos;
            let skipped = std::io::copy(&mut s.body.by_ref().take(gap), &mut std::io::sink())
                .map_err(|e| NetError::Io(e.to_string()))?;
            s.pos += skipped;
            if skipped == gap {
                return Ok(());
            }
        }
        // A server that ignores ranges answers 200 from 0: the URL check already passed, this is a public file.
        let (_, _, mut s) = get(&self.agent, &self.url, Access::Typed, offset)?;
        if s.pos < offset && offset - s.pos <= SKIP_LIMIT {
            let gap = offset - s.pos;
            s.pos += std::io::copy(&mut s.body.by_ref().take(gap), &mut std::io::sink())
                .map_err(|e| NetError::Io(e.to_string()))?;
        }
        if s.pos != offset {
            return Err(NetError::Io("the server can't seek in this file".into()));
        }
        self.stream = Some(s);
        Ok(())
    }

    /// Refill the window at `offset` with up to [`READ_AHEAD`] bytes, reconnecting on a dropped connection.
    fn fill(&mut self, offset: u64) -> Result<(), NetError> {
        let mut last = String::new();
        for _ in 0..=RECONNECTS {
            match self.try_fill(offset) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    last = e.to_string();
                    self.stream = None;
                }
            }
        }
        Err(NetError::Io(format!("connection lost: {last}")))
    }

    fn try_fill(&mut self, offset: u64) -> Result<(), NetError> {
        self.position(offset)?;
        let s = self.stream.as_mut().ok_or_else(|| NetError::Io("invariant: positioned stream".into()))?;
        self.win.clear();
        s.body
            .by_ref()
            .take(READ_AHEAD as u64)
            .read_to_end(&mut self.win)
            .map_err(|e| NetError::Io(e.to_string()))?;
        s.pos += self.win.len() as u64;
        self.win_pos = offset;
        if self.win.is_empty() && self.len.is_some_and(|l| offset < l) {
            return Err(NetError::Io("the server closed the connection early".into()));
        }
        Ok(())
    }
}

impl HttpSource {
    /// Blocking read of up to `buf.len()` bytes at `offset`; `Ok(0)` is end of data.
    pub fn read_blocking(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, NetError> {
        if self.len.is_some_and(|l| offset >= l) || buf.is_empty() {
            return Ok(0);
        }
        let in_window = offset >= self.win_pos && offset < self.win_pos + self.win.len() as u64;
        if !in_window {
            self.fill(offset)?;
        }
        let start = (offset - self.win_pos) as usize;
        let n = buf.len().min(self.win.len().saturating_sub(start));
        buf[..n].copy_from_slice(&self.win[start..start + n]);
        Ok(n)
    }

    /// The total length, if the server said.
    pub fn content_length(&self) -> Option<u64> {
        self.len
    }
}

/// Blocking: for a worker thread or a test. The player on a UI thread uses [`worker::AsyncHttpSource`].
impl rvp_host::Source for HttpSource {
    async fn size(&self) -> Option<u64> {
        self.len
    }

    async fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, rvp_host::HostError> {
        Ok(self.read_blocking(offset, buf)?)
    }

    fn name(&self) -> &str {
        &self.name
    }
}

#[cfg(test)]
mod tests {
    use super::join;

    #[test]
    fn joins_locations() {
        assert_eq!(join("http://a.b/x/y.mp3", "https://c.d/z"), "https://c.d/z");
        assert_eq!(join("http://a.b/x/y.mp3", "/z.mp3"), "http://a.b/z.mp3");
        assert_eq!(join("http://a.b/x/y.mp3", "z.mp3"), "http://a.b/x/z.mp3");
        assert_eq!(join("https://a.b/x", "//c.d/q"), "https://c.d/q");
    }
}
