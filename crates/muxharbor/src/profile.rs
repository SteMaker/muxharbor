//! Opt-in diagnostics (`MUXHARBOR_PROFILE=1`, output on stderr), cheap enough to
//! leave running all day:
//! - every 10 s (when something happened): a timestamped summary with memory use,
//!   keystroke latency and average/max durations of the timed sections;
//! - every keystroke slower than [`SLOW_KEY`] gets its own line;
//! - Ctrl+Shift+L writes a "LAG NOTICED" marker, to find the moment in the log.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

const PERIOD: Duration = Duration::from_secs(10);
const SLOW_KEY: Duration = Duration::from_millis(30);

pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUXHARBOR_PROFILE").is_some())
}

/// Wall-clock time of day, UTC, with milliseconds (no extra dependencies).
fn stamp() -> String {
    let t = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
    let s = t.as_secs();
    format!("{:02}:{:02}:{:02}.{:03} UTC", s / 3600 % 24, s / 60 % 60, s % 60, t.subsec_millis())
}

/// Resident memory in MB (Linux only).
fn rss_mb() -> Option<f64> {
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: f64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    Some(pages * 4096.0 / 1_048_576.0)
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

#[derive(Default)]
struct Stat {
    n: u32,
    total: Duration,
    max: Duration,
}

struct Period {
    start: Instant,
    timers: HashMap<&'static str, Stat>,
    keys: Vec<Duration>,
}

thread_local! {
    static PERIOD_STATS: RefCell<Option<Period>> = const { RefCell::new(None) };
}

fn with_period(f: impl FnOnce(&mut Period)) {
    PERIOD_STATS.with(|p| {
        let mut p = p.borrow_mut();
        let p = p.get_or_insert_with(|| Period { start: Instant::now(), timers: HashMap::new(), keys: Vec::new() });
        f(p);
        if p.start.elapsed() >= PERIOD {
            report(p);
            *p = Period { start: Instant::now(), timers: HashMap::new(), keys: Vec::new() };
        }
    });
}

fn report(p: &mut Period) {
    let mem = rss_mb().map(|m| format!(", memory {m:.0} MB")).unwrap_or_default();
    let keys = if p.keys.is_empty() {
        String::new()
    } else {
        p.keys.sort();
        format!(
            ", keys {} (median {:.1} ms, max {:.1} ms)",
            p.keys.len(),
            ms(p.keys[p.keys.len() / 2]),
            ms(*p.keys.last().unwrap())
        )
    };
    let mut names: Vec<_> = p.timers.iter().collect();
    names.sort_by_key(|(n, _)| *n);
    let timers: Vec<String> = names
        .iter()
        .map(|(n, st)| {
            format!("{n} {}× avg {:.2}/max {:.1} ms", st.n, ms(st.total) / st.n.max(1) as f64, ms(st.max))
        })
        .collect();
    eprintln!("[profile {}] {:.0} s{mem}{keys} | {}", stamp(), p.start.elapsed().as_secs_f64(), timers.join(", "));
}

pub struct Timer(Option<(&'static str, Instant)>);

impl Timer {
    pub fn new(name: &'static str) -> Self {
        Timer(enabled().then(|| (name, Instant::now())))
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        let Some((name, start)) = self.0 else { return };
        let d = start.elapsed();
        with_period(|p| {
            let st = p.timers.entry(name).or_default();
            st.n += 1;
            st.total += d;
            st.max = st.max.max(d);
        });
    }
}

/// Ctrl+Shift+L: the user noticed lag right now.
pub fn mark() {
    eprintln!("[profile {}] ===== LAG NOTICED (Ctrl+Shift+L) =====", stamp());
}

// ---- keystroke latency ------------------------------------------------------
//
// Measured from the moment Muxharbor handles a key until the frame showing tmux's
// echo has been drawn, split into key→echo (ssh + tmux) and echo→drawn (Muxharbor).
// Time the key spent in the OS/WSLg before reaching Muxharbor is not visible here;
// a stalled event loop shows up as high frame/data times instead.

struct KeyTrace {
    key: Instant,
    echo: Option<Instant>,
}

static TRACE: Mutex<Option<KeyTrace>> = Mutex::new(None);

pub fn key_sent() {
    if enabled() {
        *TRACE.lock().unwrap() = Some(KeyTrace { key: Instant::now(), echo: None });
    }
}

pub fn output_arrived() {
    if enabled() {
        if let Some(t) = TRACE.lock().unwrap().as_mut() {
            t.echo.get_or_insert_with(Instant::now);
        }
    }
}

pub fn frame_drawn() {
    if !enabled() {
        return;
    }
    let Some(KeyTrace { key, echo: Some(echo) }) = TRACE.lock().unwrap().take_if(|t| t.echo.is_some()) else {
        return;
    };
    let now = Instant::now();
    let total = now - key;
    if total >= SLOW_KEY {
        eprintln!(
            "[profile {}] slow key: {:.1} ms (ssh+tmux {:.1} ms, drawing {:.1} ms)",
            stamp(),
            ms(total),
            ms(echo - key),
            ms(now - echo)
        );
    }
    with_period(|p| p.keys.push(total));
}
