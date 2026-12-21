use std::time::{Duration, Instant};

use zbus::blocking::Connection;

#[cfg(feature = "overlay")]
use crate::ipc;

fn summarize(name: &str, mut samples: Vec<Duration>) {
    if samples.is_empty() {
        println!("{name:<38} (no samples)");
        return;
    }
    samples.sort_unstable();
    let n = samples.len();
    let min = samples[0].as_secs_f64() * 1000.0;
    let p50 = samples[n / 2].as_secs_f64() * 1000.0;
    let p95 = samples[(n * 95 / 100).min(n - 1)].as_secs_f64() * 1000.0;
    let max = samples[n - 1].as_secs_f64() * 1000.0;
    let avg = samples.iter().map(Duration::as_secs_f64).sum::<f64>() * 1000.0 / (n as f64);
    println!(
        "{name:<38} min={min:6.2}ms  p50={p50:6.2}ms  p95={p95:6.2}ms  max={max:6.2}ms  avg={avg:6.2}ms  (n={n})"
    );
}

fn bench_fn<F: FnMut()>(iters: usize, mut f: F) -> Vec<Duration> {
    f();
    let mut out = Vec::with_capacity(iters);
    for _ in 0..iters {
        let t0 = Instant::now();
        f();
        out.push(t0.elapsed());
    }
    out
}

pub fn run_benchmarks(iters: usize) {
    println!("media-ctl performance benchmarks ({iters} iterations each):\n");

    let mpris_samples = bench_fn(iters, || {
        let _ = media_linux_mpris::fetch_mpris_entries_native();
    });
    summarize("MPRIS2 discovery (native D-Bus)", mpris_samples);

    #[cfg(feature = "volume")]
    {
        let sink_samples = bench_fn(iters, || {
            let _ = media_linux_mpris::fetch_sink_inputs_raw();
        });
        summarize("Sink-input discovery (pactl JSON)", sink_samples);
    }

    let full_samples = bench_fn(iters, || {
        let _ = media_linux_mpris::discover_media();
    });
    summarize("Full discover_media()", full_samples);

    if let Ok(conn) = Connection::session() {
        let players = media_linux_mpris::fetch_mpris_entries_native();
        if let Some(bus) = players.first() {
            let dbus_call_samples = bench_fn(iters, || {
                let _ = conn.call_method(
                    Some(bus.as_str()),
                    "/org/mpris/MediaPlayer2",
                    Some("org.freedesktop.DBus.Properties"),
                    "Get",
                    &("org.mpris.MediaPlayer2.Player", "PlaybackStatus"),
                );
            });
            summarize("Single D-Bus MPRIS call", dbus_call_samples);
        }
    }

    #[cfg(feature = "overlay")]
    if ipc::send_ping().is_ok() {
        let ipc_samples = bench_fn(iters, || {
            let _ = ipc::send_ping();
        });
        summarize("Daemon Unix socket IPC ping", ipc_samples);

        let open_iters = iters.min(10);
        let _ = ipc::send_bench_open();
        let mut open_samples = Vec::with_capacity(open_iters);
        for _ in 0..open_iters {
            if let Ok(d) = ipc::send_bench_open() {
                open_samples.push(d);
            }
        }
        summarize("Warm GPUI overlay open_window()", open_samples);
    } else {
        println!(
            "{:<38} (daemon not running)",
            "Daemon IPC + warm open_window()"
        );
    }
}
