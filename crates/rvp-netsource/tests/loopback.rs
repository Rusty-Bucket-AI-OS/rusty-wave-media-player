//! A loopback HTTP/1.1 server inside the test serves a small fixture with range support; the source opens, seeks,
//! names, follows a checked redirect, and refuses what it must.
use rvp_host::Source;
use rvp_netsource::{Access, HttpSource, NetError, agent, playlist};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Deterministic fixture bytes (no randomness): 2 MiB: several read-ahead windows, and far seeks beyond the skip limit.
fn fixture() -> Vec<u8> {
    (0..2048 * 1024u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect()
}

/// Serve `body` at `/media/My%20Song.mp3`, a redirect at `/go` to `target`, a playlist at `/list.m3u`, 404 else.
/// Counts the requests. One thread per connection; the listener lives as long as the test process.
fn serve(body: Vec<u8>, redirect_to: &'static str) -> (String, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let base = format!("http://{}", l.local_addr().expect("addr"));
    let hits = Arc::new(AtomicUsize::new(0));
    let (body, h) = (Arc::new(body), hits.clone());
    std::thread::spawn(move || {
        for conn in l.incoming().flatten() {
            let (body, h) = (body.clone(), h.clone());
            std::thread::spawn(move || {
                let mut r = BufReader::new(conn.try_clone().expect("clone"));
                let mut w = conn;
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
                    let mut range = None;
                    loop {
                        let mut hl = String::new();
                        if r.read_line(&mut hl).unwrap_or(0) == 0 || hl.trim().is_empty() {
                            break;
                        }
                        if let Some(v) = hl.to_ascii_lowercase().strip_prefix("range: bytes=") {
                            range = v.trim().trim_end_matches('-').parse::<usize>().ok();
                        }
                    }
                    h.fetch_add(1, Ordering::SeqCst);
                    let out: Vec<u8> = match path.as_str() {
                        "/media/My%20Song.mp3" => match range {
                            Some(s) if s < body.len() => {
                                let mut o = format!(
                                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {s}-{}/{}\r\n\r\n",
                                    body.len() - s,
                                    body.len() - 1,
                                    body.len()
                                )
                                .into_bytes();
                                o.extend_from_slice(&body[s..]);
                                o
                            }
                            _ => {
                                let mut o =
                                    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len())
                                        .into_bytes();
                                o.extend_from_slice(&body);
                                o
                            }
                        },
                        "/go" => format!(
                            "HTTP/1.1 302 Found\r\nLocation: {redirect_to}\r\nContent-Length: 0\r\n\r\n"
                        )
                        .into_bytes(),
                        "/list.m3u" => {
                            let t = "#EXTM3U\n#EXTINF:3,Fixture Song\nmedia/My%20Song.mp3\n";
                            format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{t}", t.len()).into_bytes()
                        }
                        _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
                    };
                    // The client may hang up mid-body after a seek: that is expected, not a failure.
                    if w.write_all(&out).is_err() {
                        return;
                    }
                }
            });
        }
    });
    (base, hits)
}

/// Drive an async source call to completion (the source never awaits anything that pends).
fn block<F: core::future::Future>(f: F) -> F::Output {
    let mut f = core::pin::pin!(f);
    let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
    loop {
        if let core::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

fn read(src: &mut HttpSource, off: u64, n: usize) -> Vec<u8> {
    let mut out = Vec::new();
    while out.len() < n {
        let mut buf = vec![0; n - out.len()];
        let got = block(src.read_at(off + out.len() as u64, &mut buf)).expect("read");
        if got == 0 {
            break;
        }
        out.extend_from_slice(&buf[..got]);
    }
    out
}

#[test]
fn open_seek_and_title() {
    let data = fixture();
    let (base, hits) = serve(data.clone(), "http://127.0.0.1:9/none");
    let url = format!("{base}/media/My%20Song.mp3");
    let mut src = HttpSource::open(agent("rvp-test"), &url, Access::Typed).expect("open");
    assert_eq!(block(src.size()), Some(data.len() as u64));
    assert_eq!(src.name(), "My Song");
    assert!(src.insecure());
    // Sequential start, crossing the read-ahead window.
    assert_eq!(read(&mut src, 0, 300 * 1024), data[..300 * 1024]);
    // Far seek forward (a range request), then back to the start (another range request).
    assert_eq!(read(&mut src, 1900 * 1024, 4096), data[1900 * 1024..1904 * 1024]);
    assert_eq!(read(&mut src, 10, 100), data[10..110]);
    // The end reads as end of data.
    let mut b = [0u8; 8];
    assert_eq!(block(src.read_at(data.len() as u64, &mut b)).expect("eof"), 0);
    assert_eq!(read(&mut src, data.len() as u64 - 5, 100), data[data.len() - 5..]);
    // open, the far seek, back to 10, then the jump to the end: a short gap would be read through instead.
    assert_eq!(hits.load(Ordering::SeqCst), 4);
}

#[test]
fn refused_scheme_and_status() {
    let a = agent("rvp-test");
    assert!(matches!(
        HttpSource::open(a.clone(), "ftp://127.0.0.1/x.mp3", Access::Typed),
        Err(NetError::Scheme(_))
    ));
    assert!(matches!(
        HttpSource::open(a.clone(), "file:///etc/hosts", Access::Typed),
        Err(NetError::Scheme(_))
    ));
    let (base, _) = serve(fixture(), "http://127.0.0.1:9/none");
    assert!(matches!(
        HttpSource::open(a.clone(), &format!("{base}/missing.mp3"), Access::Typed),
        Err(NetError::Status(404))
    ));
    // A loopback address the user did not type is refused before any request.
    assert!(matches!(
        HttpSource::open(a, &format!("{base}/media/My%20Song.mp3"), Access::Public),
        Err(NetError::Private(_))
    ));
}

#[test]
fn redirect_to_local_is_refused() {
    // Even from a typed URL, a redirect hop must be public: this one points at loopback.
    let (base, _) = serve(fixture(), "http://127.0.0.1:9/secret");
    let r = HttpSource::open(agent("rvp-test"), &format!("{base}/go"), Access::Typed);
    assert!(matches!(r, Err(NetError::Private(_))), "{:?}", r.err());
}

#[test]
fn playlist_over_http() {
    let (base, _) = serve(fixture(), "http://127.0.0.1:9/none");
    let list = playlist::fetch(&agent("rvp-test"), &format!("{base}/list.m3u"), Access::Typed).expect("list");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].title, "Fixture Song");
    assert_eq!(list[0].url, format!("{base}/media/My%20Song.mp3"));
}
