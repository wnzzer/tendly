//! Pair local calls with the change between two Codex quota observations.
//! The first sighting of a plan can already be partway through a window.

use super::*;
use crate::accounts::{LimitWindow, Limits};

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Sample {
    minutes: f64,
    reset: i64,
    percent: f64,
}

impl Sample {
    fn new(limit: &LimitWindow) -> Option<Self> {
        Some(Self {
            minutes: limit.window_minutes?,
            reset: epoch(limit.resets_at.as_ref()?)?,
            percent: limit.used_percent,
        })
    }

    fn valid_at(self, at: i64) -> bool {
        self.minutes > 0.0
            && (0.0..=100.0).contains(&self.percent)
            && at < self.reset
            && self.reset.saturating_sub((self.minutes * 60.0) as i64) <= at
    }
}

#[derive(Clone)]
pub(crate) struct CodexReading {
    pub(crate) at: i64,
    plan: Option<String>,
    windows: [Option<Sample>; 2],
}

impl CodexReading {
    pub(crate) fn from_log(log: &LoggedLimits) -> Self {
        let plan = log.plan.as_deref().filter(|_| log.default_bucket);
        Self::new(log.observed_at, plan, &log.limits)
    }

    pub(super) fn new(at: i64, plan: Option<&str>, limits: &Limits) -> Self {
        Self {
            at,
            plan: plan
                .filter(|s| !s.trim().is_empty() && *s != "unknown")
                .map(str::to_owned),
            windows: [&limits.primary, &limits.secondary]
                .map(|limit| limit.as_ref().and_then(Sample::new)),
        }
    }
}

// Keep just the current subscription episode. A return to the same tier must
// not resurrect either its old anchor or its previously learned capacity.
#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Learning {
    pub(super) last_at: i64,
    plan: Option<String>,
    windows: [Option<Bucket>; 2],
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Bucket {
    anchor_at: i64,
    anchor: Sample,
    last_percent: f64,
    history: Vec<Learned>,
}

impl Learning {
    pub(super) fn update(
        &mut self,
        since: i64,
        mut readings: Vec<CodexReading>,
        current: &CodexReading,
    ) {
        if self.last_at < since {
            *self = Self::default();
        }
        // Independent sessions can interleave. Replay transitions even if
        // the plan is back to its previous name by the time the page opens.
        readings.sort_by_key(|reading| reading.at);
        for reading in &readings {
            self.observe(reading);
        }
        self.observe(current);
    }

    fn observe(&mut self, reading: &CodexReading) {
        if reading.at < self.last_at {
            return;
        }
        if reading.plan.is_none() || reading.plan != self.plan {
            self.windows = Default::default();
            self.plan.clone_from(&reading.plan);
        }
        self.last_at = reading.at;
        if self.plan.is_none() {
            return;
        }
        for (slot, sample) in self.windows.iter_mut().zip(reading.windows) {
            let Some(sample) = sample.filter(|s| s.valid_at(reading.at)) else {
                // A missing or malformed bucket cannot vouch for calls
                // that would otherwise be included when it reappears.
                *slot = None;
                continue;
            };
            if let Some(bucket) = slot
                && bucket.anchor.minutes == sample.minutes
                && bucket.anchor.reset.abs_diff(sample.reset) < RESET_DRIFT
                && reading.at < bucket.anchor.reset
                && sample.percent >= bucket.last_percent
            {
                bucket.last_percent = sample.percent;
                continue;
            }
            // A normal rollover preserves learned sizes but never the
            // numerator or percentage. Early resets, regressions and duration
            // changes are ambiguous, so start those with no prior estimate.
            let history = slot
                .take()
                .filter(|old| {
                    old.anchor.minutes == sample.minutes && reading.at >= old.anchor.reset
                })
                .map(|old| old.history)
                .unwrap_or_default();
            *slot = Some(Bucket {
                anchor_at: reading.at,
                anchor: sample,
                last_percent: sample.percent,
                history,
            });
        }
    }

    pub(super) fn size(
        &mut self,
        reading: &CodexReading,
        index: usize,
        calls: &[Call],
        prices: &Prices,
    ) -> Option<(u64, f64)> {
        let sample = reading.windows[index]?;
        let bucket = self.windows[index].as_mut()?;
        if reading.at != self.last_at || reading.plan != self.plan {
            return None;
        }
        // Each integer percentage can be off by half a point. Allow for
        // both ends and wait for at least five points of signal (at most
        // 20% rounding uncertainty). Never divide a partial log by the
        // cumulative percentage, even as a low-confidence fallback.
        let delta = sample.percent - bucket.anchor.percent;
        if delta >= 5.0 && reading.at > bucket.anchor_at {
            let mut tokens = 0;
            let mut cost = 0.0;
            for call in calls.iter().filter(|call| {
                call.provider == ProviderKind::Codex
                    && call.at > bucket.anchor_at
                    && call.at <= reading.at
            }) {
                tokens += call.tokens.total();
                cost += prices.cost(call).unwrap_or_default();
            }
            if tokens > 0 {
                let share = ((sample.percent + 0.5).min(100.0)
                    - (bucket.anchor.percent - 0.5).max(0.0))
                    / 100.0;
                learn(
                    &mut bucket.history,
                    bucket.anchor.reset,
                    ((tokens as f64 / share) as u64, cost / share),
                );
            }
        }
        capacity(&bucket.history)
    }
}
