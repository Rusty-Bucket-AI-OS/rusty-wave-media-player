//! A random-access [`Source`] over a local file or an http(s) URL.
//!
//! A queue or library id that starts with `http://` or `https://` opens an [`AsyncHttpSource`]: a worker thread does the
//! connecting, the range reads and the reconnects, so a slow server never blocks the window (reads are `Pending` until
//! the data is there). Anything else is a path. The id reached the queue because the user added it, so the URL counts
//! as typed ([`Access::Typed`]): a NAS or dev server on the local network may be opened; redirects must be public.
use rvp_host::{HostError, Source};
use rvp_netsource::Access;
use rvp_netsource::worker::AsyncHttpSource;
use std::io::{Read, Seek, SeekFrom};

/// Whether `id` names a network URL rather than a path.
pub fn is_url(id: &str) -> bool {
    let l = id.get(..8).unwrap_or(id).to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://")
}

enum Inner {
    File { file: std::fs::File, len: u64, pos: u64 },
    Http(Box<AsyncHttpSource>),
}

/// A file or URL opened for the player.
pub struct MediaSource {
    inner: Inner,
    name: String,
}

impl MediaSource {
    /// Open `id`: a path, or an http(s) URL (returns at once; a worker connects).
    pub fn open(id: &str) -> Result<Self, HostError> {
        if is_url(id) {
            let ua = rvp_update::user_agent(env!("CARGO_PKG_VERSION"));
            let src = AsyncHttpSource::open(rvp_netsource::agent(&ua), id, Access::Typed)?;
            let name = src.name().to_string();
            return Ok(Self { inner: Inner::Http(Box::new(src)), name });
        }
        let file = std::fs::File::open(id).map_err(|e| HostError(format!("{id}: {e}")))?;
        let len = file.metadata().map_err(|e| HostError(e.to_string()))?.len();
        let name =
            std::path::Path::new(id).file_name().map_or(id.to_string(), |n| n.to_string_lossy().into());
        Ok(Self { inner: Inner::File { file, len, pos: 0 }, name })
    }
}

impl Source for MediaSource {
    async fn size(&self) -> Option<u64> {
        match &self.inner {
            Inner::File { len, .. } => Some(*len),
            Inner::Http(h) => h.size().await,
        }
    }

    async fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, HostError> {
        match &mut self.inner {
            Inner::File { file, pos, .. } => {
                if *pos != offset {
                    file.seek(SeekFrom::Start(offset)).map_err(|e| HostError(e.to_string()))?;
                    *pos = offset;
                }
                let n = file.read(buf).map_err(|e| HostError(e.to_string()))?;
                *pos += n as u64;
                Ok(n)
            }
            Inner::Http(h) => h.read_at(offset, buf).await,
        }
    }

    fn name(&self) -> &str {
        &self.name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_and_paths() {
        assert!(
            is_url("https://x.org/a.mp3")
                && is_url("HTTP://x/a")
                && !is_url("/home/a.mp3")
                && !is_url("http")
        );
        // A refused scheme is never treated as a URL: it opens as a (missing) path and fails plainly.
        assert!(MediaSource::open("ftp://x.org/a.mp3").is_err());
    }
}
