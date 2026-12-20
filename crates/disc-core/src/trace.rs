//! A small in-memory ring of recent low-level steps, so a failure report can carry a trace
//! without asking the user to reproduce it with an environment variable set.

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};

/// How many trace lines are kept. Enough for one burn or calibration without growing.
pub const TRACE_CAP: usize = 512;

static TRACE: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();

fn ring() -> &'static Mutex<VecDeque<String>> {
    TRACE.get_or_init(|| Mutex::new(VecDeque::with_capacity(TRACE_CAP)))
}

/// Records one step, dropping the oldest when the ring is full.
pub fn push_trace(step: &str) {
    let mut ring = ring().lock().unwrap_or_else(|e| e.into_inner());
    if ring.len() >= TRACE_CAP {
        ring.pop_front();
    }
    ring.push_back(step.to_string());
}

/// The recorded steps, oldest first.
pub fn recent_trace() -> Vec<String> {
    ring().lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_recent_steps_in_order() {
        for i in 0..TRACE_CAP + 20 {
            push_trace(&format!("trace-test-{i}"));
        }
        let recent = recent_trace();
        assert_eq!(recent.len(), TRACE_CAP);
        let last = format!("trace-test-{}", TRACE_CAP + 19);
        assert_eq!(recent.last().map(String::as_str), Some(last.as_str()));
        assert_eq!(recent.first().map(String::as_str), Some("trace-test-20"));
    }
}
