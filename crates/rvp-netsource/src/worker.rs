//! [`AsyncHttpSource`]: the [`HttpSource`] on a worker thread, so a slow or stalled server never blocks the caller.
//!
//! Opening returns at once; the worker connects (and, for [`Access::Public`], resolves and checks the host) and then
//! answers chunk requests of [`CHUNK`] bytes. The player's futures never rely on wakers (see `rvp_core::task`): while
//! the connection or a chunk is not there yet, `size` and `read_at` return `Pending` and are polled again on the next
//! tick. The next chunk is prefetched while the current one is read. The worker ends when the source is dropped
//! (after any request it is blocked in, bounded by the timeouts).
use crate::{Access, HttpSource, NetError, check, title_from_url};
use core::task::Poll;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};

/// Bytes per worker request.
pub const CHUNK: u64 = crate::READ_AHEAD as u64;
/// Chunks kept in memory (the one being read, the prefetched one, and a little back-seek slack).
const CACHE: usize = 4;

/// What the worker reports once it has connected: the length, or why it could not open.
type Ready = Arc<Mutex<Option<Result<Option<u64>, NetError>>>>;

/// A non-blocking HTTP(S) source backed by a worker thread.
pub struct AsyncHttpSource {
    name: String,
    ready: Ready,
    req: Sender<u64>,
    resp: Receiver<(u64, Result<Vec<u8>, NetError>)>,
    /// Chunk index being fetched, if any.
    inflight: Option<u64>,
    cache: Vec<(u64, Vec<u8>)>,
}

impl AsyncHttpSource {
    /// Start opening `url` on a worker. Fails at once only for a malformed URL or a refused scheme.
    pub fn open(agent: ureq::Agent, url: &str, access: Access) -> Result<Self, NetError> {
        let url = check(url, Access::Typed)?.url; // syntax and scheme only: no DNS on the caller's thread
        let ready: Ready = Arc::new(Mutex::new(None));
        let (req_tx, req_rx) = channel::<u64>();
        let (resp_tx, resp_rx) = channel();
        let r = ready.clone();
        let u = url.clone();
        std::thread::Builder::new()
            .name("rvp-netsource".into())
            .spawn(move || work(agent, &u, access, &r, &req_rx, &resp_tx))
            .map_err(|e| NetError::Io(format!("cannot start the network worker: {e}")))?;
        Ok(Self {
            name: title_from_url(&url),
            ready,
            req: req_tx,
            resp: resp_rx,
            inflight: None,
            cache: Vec::new(),
        })
    }

    /// The connection state: `Pending` until the worker has connected.
    fn poll_ready(&self) -> Poll<Result<Option<u64>, NetError>> {
        match self.ready.lock() {
            Ok(g) => g.clone().map_or(Poll::Pending, Poll::Ready),
            Err(_) => Poll::Ready(Err(NetError::Io("invariant: network worker panicked".into()))),
        }
    }

    fn cached(&self, idx: u64) -> Option<&[u8]> {
        self.cache.iter().find(|c| c.0 == idx).map(|c| c.1.as_slice())
    }

    /// Take finished chunks from the worker into the cache; an error for the chunk being waited on is returned.
    fn drain(&mut self) -> Result<(), NetError> {
        loop {
            match self.resp.try_recv() {
                Ok((idx, res)) => {
                    if self.inflight == Some(idx) {
                        self.inflight = None;
                    }
                    let data = res?;
                    if self.cache.len() >= CACHE {
                        self.cache.remove(0);
                    }
                    self.cache.push((idx, data));
                }
                Err(TryRecvError::Empty) => return Ok(()),
                Err(TryRecvError::Disconnected) => {
                    return Err(NetError::Io("the network worker stopped".into()));
                }
            }
        }
    }

    fn request(&mut self, idx: u64) {
        if self.inflight.is_none() && self.cached(idx).is_none() && self.req.send(idx).is_ok() {
            self.inflight = Some(idx);
        }
    }

    /// One non-blocking attempt at a read.
    fn poll_read(&mut self, offset: u64, buf: &mut [u8]) -> Poll<Result<usize, NetError>> {
        let len = match self.poll_ready() {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(r) => r?,
        };
        if len.is_some_and(|l| offset >= l) || buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        if let Err(e) = self.drain() {
            return Poll::Ready(Err(e));
        }
        let idx = offset / CHUNK;
        let Some(chunk) = self.cached(idx) else {
            self.request(idx);
            return Poll::Pending;
        };
        let at = (offset - idx * CHUNK) as usize;
        let n = buf.len().min(chunk.len().saturating_sub(at));
        buf[..n].copy_from_slice(&chunk[at..at + n]);
        let full = chunk.len() as u64 == CHUNK;
        if full && len.is_none_or(|l| (idx + 1) * CHUNK < l) {
            self.request(idx + 1); // prefetch
        }
        Poll::Ready(Ok(n))
    }
}

/// The worker: connect, report, then serve chunk requests until the source is dropped.
fn work(
    agent: ureq::Agent,
    url: &str,
    access: Access,
    ready: &Ready,
    req: &Receiver<u64>,
    resp: &Sender<(u64, Result<Vec<u8>, NetError>)>,
) {
    let opened = HttpSource::open(agent, url, access);
    let state = opened.as_ref().map(HttpSource::content_length).map_err(Clone::clone);
    if let Ok(mut g) = ready.lock() {
        *g = Some(state);
    }
    let Ok(mut src) = opened else { return };
    while let Ok(idx) = req.recv() {
        let mut data = vec![0u8; CHUNK as usize];
        let mut got = 0;
        let res = loop {
            match src.read_blocking(idx * CHUNK + got as u64, &mut data[got..]) {
                Ok(0) => break Ok(()),
                Ok(n) => {
                    got += n;
                    if got == data.len() {
                        break Ok(());
                    }
                }
                Err(e) => break Err(e),
            }
        };
        data.truncate(got);
        if resp.send((idx, res.map(|()| data))).is_err() {
            return;
        }
    }
}

impl rvp_host::Source for AsyncHttpSource {
    async fn size(&self) -> Option<u64> {
        core::future::poll_fn(|_| self.poll_ready()).await.ok().flatten()
    }

    async fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize, rvp_host::HostError> {
        Ok(core::future::poll_fn(|_| self.poll_read(offset, buf)).await?)
    }

    fn name(&self) -> &str {
        &self.name
    }
}
