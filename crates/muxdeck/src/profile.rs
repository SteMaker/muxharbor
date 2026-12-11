//! Opt-in timing (`MUXDECK_PROFILE=1`): prints average/max durations every 2 s.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MUXDECK_PROFILE").is_some())
}

#[derive(Default)]
struct Stat {
    n: u32,
    total: Duration,
    max: Duration,
}

thread_local! {
    static STATS: RefCell<(Option<Instant>, HashMap<&'static str, Stat>)> = RefCell::new((None, HashMap::new()));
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
        STATS.with(|s| {
            let (last, map) = &mut *s.borrow_mut();
            let st = map.entry(name).or_default();
            st.n += 1;
            st.total += d;
            st.max = st.max.max(d);
            let now = Instant::now();
            if last.is_none_or(|l| now - l > Duration::from_secs(2)) {
                *last = Some(now);
                let mut names: Vec<_> = map.iter().collect();
                names.sort_by_key(|(n, _)| *n);
                for (n, st) in names {
                    eprintln!(
                        "[profile] {n}: {} calls, avg {:.2} ms, max {:.2} ms",
                        st.n,
                        st.total.as_secs_f64() * 1000.0 / st.n.max(1) as f64,
                        st.max.as_secs_f64() * 1000.0
                    );
                }
                map.clear();
            }
        });
    }
}
