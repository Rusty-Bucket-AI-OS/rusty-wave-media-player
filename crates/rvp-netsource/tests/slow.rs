//! A deliberately stalled loopback server: opening and reading must never block the caller. The server holds every
//! answer until the test opens a gate (a channel, no sleeps), and the source must report `Pending` meanwhile.
use core::task::{Context, Poll, Waker};
use rvp_host::Source;
use rvp_netsource::worker::AsyncHttpSource;
use rvp_netsource::{Access, agent};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

fn fixture() -> Vec<u8> {
    (0..700 * 1024u32).map(|i| (i.wrapping_mul(2654435761) >> 11) as u8).collect()
}

/// Serve `body` with ranges; each request waits for one token from the returned gate.
fn serve(body: Vec<u8>) -> (String, Sender<()>) {
    let l = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let base = format!("http://{}", l.local_addr().expect("addr"));
    let (gate_tx, gate_rx) = channel::<()>();
    let gate: Arc<Mutex<Receiver<()>>> = Arc::new(Mutex::new(gate_rx));
    let body = Arc::new(body);
    std::thread::spawn(move || {
        for conn in l.incoming().flatten() {
            let (body, gate) = (body.clone(), gate.clone());
            std::thread::spawn(move || {
                let mut r = BufReader::new(conn.try_clone().expect("clone"));
                let mut w = conn;
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let mut start = 0usize;
                    loop {
                        let mut hl = String::new();
                        if r.read_line(&mut hl).unwrap_or(0) == 0 || hl.trim().is_empty() {
                            break;
                        }
                        if let Some(v) = hl.to_ascii_lowercase().strip_prefix("range: bytes=") {
                            start = v.trim().trim_end_matches('-').parse().unwrap_or(0);
                        }
                    }
                    if gate.lock().expect("gate").recv().is_err() {
                        return;
                    }
                    let head = if start > 0 {
                        format!(
                            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{}/{}\r\n\r\n",
                            body.len() - start,
                            body.len() - 1,
                            body.len()
                        )
                    } else {
                        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len())
                    };
                    if w.write_all(head.as_bytes()).and_then(|()| w.write_all(&body[start..])).is_err() {
                        return;
                    }
                }
            });
        }
    });
    (base, gate_tx)
}

fn poll<F: Future>(f: core::pin::Pin<&mut F>) -> Poll<F::Output> {
    f.poll(&mut Context::from_waker(Waker::noop()))
}

/// Poll until ready, yielding the thread between polls (the worker and the server run meanwhile).
fn wait<F: Future>(f: F) -> F::Output {
    let mut f = core::pin::pin!(f);
    loop {
        if let Poll::Ready(v) = poll(f.as_mut()) {
            return v;
        }
        std::thread::yield_now();
    }
}

#[test]
fn stalled_server_never_blocks_the_caller() {
    let data = fixture();
    let (base, gate) = serve(data.clone());
    // Returns at once although the server has not answered.
    let mut src =
        AsyncHttpSource::open(agent("rvp-test"), &format!("{base}/a/Slow%20Tune.ogg"), Access::Typed)
            .expect("open");
    assert_eq!(src.name(), "Slow Tune");
    {
        let size = core::pin::pin!(src.size());
        assert!(poll(size).is_pending(), "size must wait for the connection, not block");
    }
    let mut buf = [0u8; 100];
    {
        let read = core::pin::pin!(src.read_at(0, &mut buf));
        assert!(poll(read).is_pending());
    }
    gate.send(()).expect("open gate"); // the response head and body of the opening GET
    assert_eq!(wait(src.size()), Some(data.len() as u64));
    let mut got = vec![0u8; 1000];
    let n = wait(src.read_at(5, &mut got)).expect("read");
    assert_eq!(&got[..n], &data[5..5 + n]);
    assert!(n > 0);
    // A far seek needs a new range request: pending until the server is let through again.
    let far = 650 * 1024;
    let mut b2 = [0u8; 64];
    {
        let read = core::pin::pin!(src.read_at(far, &mut b2));
        assert!(poll(read).is_pending());
    }
    // The prefetch of chunk 1 and the far chunk each may need a request: let a few through.
    for _ in 0..4 {
        let _ = gate.send(());
    }
    let n = wait(src.read_at(far, &mut b2)).expect("far read");
    assert_eq!(&b2[..n], &data[far as usize..far as usize + n]);
}

#[test]
fn failed_open_is_reported_not_hung() {
    // Nothing listens on this loopback port once the listener is dropped.
    let port = TcpListener::bind("127.0.0.1:0").expect("bind").local_addr().expect("addr").port();
    let mut src =
        AsyncHttpSource::open(agent("rvp-test"), &format!("http://127.0.0.1:{port}/x.mp3"), Access::Typed)
            .expect("open");
    let mut b = [0u8; 4];
    assert!(wait(src.read_at(0, &mut b)).is_err());
    assert_eq!(wait(src.size()), None);
    assert!(AsyncHttpSource::open(agent("rvp-test"), "gopher://x/y", Access::Typed).is_err());
}
