//! Measure a library scan the way the desktop app does it: the same app, host, tick intervals and drawing, without a window.
//!
//! ```text
//! tools/gen-big-library.py /mnt/scratch/rvp-scratch/scan-lib
//! XDG_CONFIG_HOME=(an empty folder) nice -n 10 cargo run --release -p rvp-host-desktop --example scan_bench -- /mnt/scratch/rvp-scratch/scan-lib DATA_DIR
//! ```
//!
//! An empty DATA_DIR measures the first scan; run again with the same one, it measures the rescan of an unchanged library. Prints wall time
//! (from the start of the app to the end of the scan, the folder walk included), CPU time, the longest tick, and the frames drawn.
use rvp_host_desktop::{codecs::DesktopCodecs, host::DesktopHost};
use rvp_ui::UiConfig;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// User and system CPU seconds of this process, all threads.
fn cpu_secs() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let after = stat.rsplit_once(')').map_or("", |x| x.1);
    let f: Vec<f64> = after.split_whitespace().skip(11).take(2).filter_map(|s| s.parse().ok()).collect();
    f.iter().sum::<f64>() / 100.0 // USER_HZ is 100 on every Linux we build for
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [lib, data] = args.as_slice() else {
        eprintln!("usage: scan_bench LIBRARY DATA_DIR");
        std::process::exit(2);
    };
    // The first run adds the person's own Music and Videos folders: never read those here.
    if !rvp_host_desktop::host::standard_folders().is_empty() {
        eprintln!(
            "scan_bench: set XDG_CONFIG_HOME to an empty folder, or the first run would scan your own Music folder"
        );
        std::process::exit(2);
    }
    let mut host = DesktopHost::new(data.into(), true);
    host.surface.size = (1280, 720, 1.0);
    let mut app = rvp_app::App::new(Rc::new(DesktopCodecs::ours_only()), UiConfig { reduce_motion: false });
    app.ui_mut().set_mode(rvp_ui::Mode::Library);
    let t0 = Instant::now();
    let cpu0 = cpu_secs();
    host.library.add(lib.into());
    let (mut started, mut idle) = (false, 0);
    loop {
        app.tick(&mut host);
        let scanning = app.scan_status().is_some();
        started |= scanning || app.library().track_count() > 0 && app.library().report.unchanged > 0;
        // Done when a scan was seen and nothing has been going on for a while.
        idle = if scanning { 0 } else { idle + 1 };
        if started && idle > 5 {
            break;
        }
        // What the window's loop does (`Shell::interval`).
        std::thread::sleep(Duration::from_millis(if scanning { 8 } else { 16 }));
    }
    let (wall, cpu) = (t0.elapsed().as_secs_f64(), cpu_secs() - cpu0);
    assert_eq!(app.library().roots().len(), 1, "only the given library may be scanned");
    let (p, r) = (app.perf(), app.library().report);
    println!(
        "wall {wall:.2} s, cpu {cpu:.2} s ({:.0} %), ticks {}, longest tick {:.0} ms, drawing {:.2} s, frames {}; {} tracks, {} albums; {r:?}",
        100.0 * cpu / wall,
        p.ticks,
        p.max_tick_us as f64 / 1000.0,
        p.render_us as f64 / 1e6,
        host.surface.presents,
        app.library().track_count(),
        app.library().albums().len(),
    );
}
