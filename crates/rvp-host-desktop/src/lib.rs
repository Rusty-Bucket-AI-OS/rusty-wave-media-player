//! The desktop host (Linux and Windows) and the `rusty-wave` application: a `winit` window, `softbuffer` pixels, `cpal` audio, `rfd`
//! dialogs, drag and drop, full screen, HiDPI, the system media controls (MPRIS, SMTC), real files for the library and settings, and
//! decoding on worker threads.
//!
//! It implements the host traits of `rvp-host` and runs `rvp_app::App`; nothing in it knows about browsers or Rusty Bucket.
#![deny(missing_docs)]

pub mod audio;
pub mod audio_watch;
pub mod cli;
pub mod codecs;
pub mod dialogs;
pub mod fonts;
pub mod host;
pub mod input;
pub mod links;
#[cfg(all(feature = "mcp", unix))]
pub mod mcp;
#[cfg(all(feature = "mcp", unix))]
mod mcp_bridge;
pub mod media;
pub mod net;
#[cfg(target_os = "linux")]
pub mod outputs;
pub mod services;
pub mod smoke;
pub mod source;
pub mod storage;
pub mod update_cli;
pub mod walk;
pub mod window;
pub mod writer;

pub use links::open_url;

pub use window::{APP_ID, APP_NAME};

/// The program: parse the command line, run the window, return the exit code.
pub fn main_with_args(args: Vec<String>) -> i32 {
    #[cfg(all(feature = "mcp", unix))]
    if args.first().map(String::as_str) == Some("--mcp") {
        let Some(path) = mcp::socket_path() else {
            eprintln!("rusty-wave: --mcp needs XDG_RUNTIME_DIR");
            return 1;
        };
        return mcp_bridge::run(&path, &args[1..]);
    }
    let opts = match cli::parse(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("rusty-wave: {e}");
            return 2;
        }
    };
    if opts.help {
        print!("{}", cli::HELP);
        #[cfg(all(feature = "mcp", unix))]
        print!("{}", cli::MCP_HELP);
        return 0;
    }
    if opts.version {
        println!("rusty-wave {}", env!("CARGO_PKG_VERSION"));
        return 0;
    }
    if opts.update_now {
        return update_cli::update_now(&opts);
    }
    if let Some(action) = opts.integration.clone() {
        return update_cli::integration(&opts, &action);
    }
    let dir = window::data_dir(&opts);
    window::run(opts, dir)
}
