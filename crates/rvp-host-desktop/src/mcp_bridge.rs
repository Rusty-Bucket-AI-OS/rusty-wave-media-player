//! `rusty-wave --mcp`: what an MCP client starts. Standard input and output on one side, the running app's control socket on the other.
//!
//! MCP clients start their servers with every session, used or not, so connecting must not open a window. While no app is running the
//! bridge answers for itself what needs none (the handshake, the list of tools) and starts the app at the first valid tool call; from then
//! on it only passes bytes. A resource read does not start it: it is answered with the reason.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rvp_mcp::control::{ControlError, Reply, Request};
use rvp_mcp::{Player, Server, method_of};

/// How long the app may take from its start until it listens.
const START_WITHIN: Duration = Duration::from_secs(20);
/// How often to look whether it does.
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// The player while no app is running: it can only say why.
struct Absent {
    why: String,
    /// A request got this far, so it was valid and needs the app.
    asked: bool,
}

impl Player for Absent {
    fn control(&mut self, _: Request) -> Result<Reply, ControlError> {
        self.asked = true;
        Err(ControlError::Unavailable(self.why.clone()))
    }
}

/// Run the bridge until either side hangs up. `app_args` go to the app if the bridge starts it. Returns the exit code.
pub fn run(path: &Path, app_args: &[String]) -> i32 {
    let mut input = BufReader::new(std::io::stdin());
    let attached = match UnixStream::connect(path) {
        Ok(app) => Ok(Some(BufReader::new(app))),
        Err(_) => until_needed(&mut input, &mut std::io::stdout(), path, || start_app(path, app_args)),
    };
    let result = attached.and_then(|app| app.map_or(Ok(()), |app| pass_on(input, app)));
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("rusty-wave: MCP bridge: {e}");
            1
        }
    }
}

/// Answer without an app until a request needs one and there is one; then hand that request over and return the connection, or `None`
/// when the input ends first. `start` starts the app and connects to it, or says why it cannot.
fn until_needed(
    input: &mut impl BufRead,
    output: &mut impl Write,
    path: &Path,
    start: impl Fn() -> Result<UnixStream, String>,
) -> std::io::Result<Option<BufReader<UnixStream>>> {
    let absent = Absent { why: "Rusty Wave is not running; a tool call starts it".into(), asked: false };
    let mut server = Server::new(absent, env!("CARGO_PKG_VERSION"));
    // The app has its own session: it needs the handshake this one answered.
    let mut hello = None;
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        if line.trim().is_empty() {
            continue;
        }
        let method = method_of(&line);
        server.player_mut().asked = false;
        let mut reply = server.handle_line(&line);
        if server.player().asked {
            // The person may have opened the app meanwhile.
            let app = match UnixStream::connect(path) {
                Ok(app) => Ok(app),
                Err(_) if method.as_deref() == Some("tools/call") => start(),
                Err(_) => Err(server.player().why.clone()),
            };
            match app {
                Ok(app) => return hand_over(app, hello.as_deref(), &line).map(Some),
                Err(why) => {
                    let usual = std::mem::replace(&mut server.player_mut().why, why);
                    reply = server.handle_line(&line);
                    server.player_mut().why = usual;
                }
            }
        }
        if method.as_deref() == Some("initialize") {
            hello = Some(line.clone());
        }
        if let Some(mut reply) = reply {
            reply.push('\n');
            output.write_all(reply.as_bytes())?;
            output.flush()?;
        }
    }
}

/// Repeat the handshake to the app, whose answer the client already has, and pass it the request that needed it.
fn hand_over(mut app: UnixStream, hello: Option<&str>, line: &str) -> std::io::Result<BufReader<UnixStream>> {
    let mut from_app = BufReader::new(app.try_clone()?);
    if let Some(hello) = hello {
        app.write_all(hello.as_bytes())?;
        from_app.read_line(&mut String::new())?;
    }
    app.write_all(line.as_bytes())?;
    Ok(from_app)
}

/// Start the app like the person would, independent of this bridge, and connect once it listens.
fn start_app(path: &Path, args: &[String]) -> Result<UnixStream, String> {
    let failed = |e: &dyn std::fmt::Display| format!("Rusty Wave could not be started: {e}");
    // An AppImage is started from its file: the copy this bridge runs from goes away with the bridge.
    let exe = match std::env::var_os("APPIMAGE").filter(|f| Path::new(f).is_file()) {
        Some(file) => file.into(),
        None => std::env::current_exe().map_err(|e| failed(&e))?,
    };
    let mut command = Command::new(exe);
    // Its output must not get into the protocol, and a client that ends its server's process group must not end the player.
    command.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
    for v in ["APPDIR", "ARGV0", "OWD", "APPIMAGE"] {
        command.env_remove(v);
    }
    let mut app = command.spawn().map_err(|e| failed(&e))?;
    let deadline = Instant::now() + START_WITHIN;
    loop {
        if let Ok(stream) = UnixStream::connect(path) {
            return Ok(stream);
        }
        if let Some(status) = app.try_wait().map_err(|e| failed(&e))? {
            return Err(failed(&format!("it ended at once ({status}); is there a desktop session?")));
        }
        if Instant::now() >= deadline {
            return Err("Rusty Wave was started but is not answering yet; try again in a moment".into());
        }
        std::thread::sleep(LOOK_EVERY);
    }
}

/// Pass everything on, both ways, until the app or the client hangs up.
fn pass_on(mut input: impl Read + Send + 'static, mut app: BufReader<UnixStream>) -> std::io::Result<()> {
    let mut to_app = app.get_ref().try_clone()?;
    std::thread::spawn(move || {
        let _ = relay(&mut input, &mut to_app);
        let _ = to_app.shutdown(std::net::Shutdown::Write);
    });
    relay(&mut app, &mut std::io::stdout())
}

/// Pass on what arrives as soon as it arrives, until the end of input. Not `std::io::copy`: that moves bulk data (through `splice` between
/// pipes and sockets on Linux) and was seen to hold back the end of a message until the connection closed.
fn relay(from: &mut impl Read, to: &mut impl Write) -> std::io::Result<()> {
    let mut buf = [0u8; 16 * 1024];
    loop {
        match from.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                to.write_all(&buf[..n])?;
                to.flush()?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const HELLO: &str =
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}"#;

    fn call(tool: &str, args: &str) -> String {
        format!(
            r#"{{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{{"name":"{tool}","arguments":{args}}}}}"#
        )
    }

    /// Feed `lines` to a bridge with no app; returns what it answered, how often it tried to start one, and the connection.
    fn feed(
        lines: &[&str],
        start: Result<UnixStream, String>,
    ) -> (Vec<String>, u32, Option<BufReader<UnixStream>>) {
        let (starts, start) = (Cell::new(0), Cell::new(Some(start)));
        let mut out = Vec::new();
        let input = lines.join("\n") + "\n";
        let nowhere = Path::new("/nonexistent/control.sock");
        let app = until_needed(&mut input.as_bytes(), &mut out, nowhere, || {
            starts.set(starts.get() + 1);
            start.take().unwrap_or_else(|| Err("again".into()))
        })
        .unwrap();
        let out = String::from_utf8(out).unwrap().lines().map(str::to_string).collect();
        (out, starts.get(), app)
    }

    #[test]
    fn connecting_listing_and_mistakes_do_not_start_the_app() {
        let (out, starts, app) = feed(
            &[
                HELLO,
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
                r#"{"jsonrpc":"2.0","id":3,"method":"resources/read","params":{"uri":"rusty-wave://queue"}}"#,
                &call("no_such_tool", "{}"),
                &call("set_volume", r#"{"level":"loud"}"#),
                "not json",
            ],
            Err("unused".into()),
        );
        assert_eq!((starts, app.is_none(), out.len()), (0, true, 6), "{out:#?}");
        assert!(out[0].contains("serverInfo") && out[1].contains("get_now_playing"), "{out:#?}");
        assert!(out[2].contains("not running"), "{}", out[2]);
    }

    #[test]
    fn the_first_tool_call_starts_the_app_and_is_handed_over_after_the_handshake() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let app = std::thread::spawn(move || {
            let mut from = BufReader::new(theirs.try_clone().unwrap());
            let (mut hello, mut request) = (String::new(), String::new());
            from.read_line(&mut hello).unwrap();
            (&theirs).write_all(b"the app's own hello\n").unwrap();
            from.read_line(&mut request).unwrap();
            (&theirs).write_all(b"the answer\n").unwrap();
            (hello, request)
        });
        let tool = call("get_now_playing", "{}");
        let (out, starts, rest) = feed(&[HELLO, &tool], Ok(ours));
        assert_eq!((starts, out.len()), (1, 1), "only the bridge's own hello reaches the client: {out:#?}");
        let mut answer = String::new();
        rest.unwrap().read_line(&mut answer).unwrap();
        assert_eq!(answer, "the answer\n");
        assert_eq!(app.join().unwrap(), (format!("{HELLO}\n"), format!("{tool}\n")));
    }

    #[test]
    fn an_app_that_cannot_start_is_a_tool_error_and_the_next_call_tries_again() {
        let tool = call("get_now_playing", "{}");
        let (out, starts, app) = feed(&[HELLO, &tool, &tool], Err("no display".into()));
        assert_eq!((starts, app.is_none()), (2, true));
        assert!(out[1].contains("no display") && out[1].contains(r#""isError":true"#), "{}", out[1]);
        assert!(out[2].contains("again"), "{}", out[2]);
    }
}
