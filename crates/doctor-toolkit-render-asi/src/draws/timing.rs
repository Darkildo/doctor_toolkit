//! Allocation-free frame timing on the presentation thread. Integer bins
//! of 0.1 ms, saturating at 250 ms. Include hitches, flag trace windows.
const LAST: usize = 2500;

pub struct Window {
    bins: Box<[u32]>,
    last: Option<u64>,
    samples: u32,
    peak: u64,
    trace: bool,
    previous_trace: bool,
    sequence: u32,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            bins: vec![0; LAST + 1].into_boxed_slice(),
            last: None,
            samples: 0,
            peak: 0,
            trace: false,
            previous_trace: false,
            sequence: 0,
        }
    }
}

impl Window {
    pub fn frame(&mut self, now: u64, freq: u64, traced: bool) {
        self.trace |= traced || self.previous_trace;
        self.previous_trace = traced;
        if let Some(prev) = self.last.replace(now) {
            let us = now.saturating_sub(prev).saturating_mul(1_000_000) / freq.max(1);
            self.peak = self.peak.max(us);
            self.samples += 1;
            self.bins[(us / 100).min(LAST as u64) as usize] += 1;
        }
    }

    fn rank(&self, percent: u64) -> usize {
        let rank = (u64::from(self.samples) * percent).div_ceil(100);
        let mut n = 0;
        self.bins
            .iter()
            .position(|&b| {
                n += u64::from(b);
                n >= rank
            })
            .unwrap_or(LAST)
    }

    pub fn report(&mut self, active: bool) -> String {
        let out = format!(
            "frame-ab: window={} enabled={} samples={} p50={} p95={} p99={} unit=0.1ms overflow={} max_us={} traced={}",
            self.sequence,
            u8::from(active),
            self.samples,
            self.rank(50),
            self.rank(95),
            self.rank(99),
            self.bins[LAST],
            self.peak,
            u8::from(self.trace)
        );
        self.bins.fill(0);
        self.peak = 0;
        self.samples = 0;
        self.trace = false;
        self.sequence += 1;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn percentile_tail_and_new_window() {
        let mut window = Window::default();
        for n in 0..=99 {
            window.frame(n * 10, 1000, false);
        }
        window.frame(1990, 1000, true);
        assert_eq!(
            (window.rank(50), window.rank(99), window.rank(100)),
            (100, 100, LAST)
        );
        assert!(
            window
                .report(true)
                .contains("overflow=1 max_us=1000000 traced=1")
        );
        window.frame(2010, 1000, false);
        assert!(window.trace);
        assert_eq!((window.samples, window.rank(99)), (1, 200));
    }
}
