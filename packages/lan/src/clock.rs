//! What time it is at the server.

use std::collections::VecDeque;
use std::time::Instant;

/// Enough of the last answers to have a quick one among them.
const ANSWERS: usize = 12;

struct Answer {
    /// How long it took to come, in ms.
    took: f64,
    /// How far the server's clock is ahead of ours, in ms.
    ahead: f64,
}

pub struct Clock {
    start: Instant,
    answers: VecDeque<Answer>,
}

impl Clock {
    pub fn new() -> Self {
        Self { start: Instant::now(), answers: VecDeque::new() }
    }

    /// Our own time, in ms.
    pub fn own(&self) -> f64 {
        self.start.elapsed().as_secs_f64() * 1000.0
    }

    /// The server had `server` ms on its clock while its answer to a question asked at `asked` was made.
    pub fn learn(&mut self, asked: u32, server: u32) {
        self.learn_at(self.own(), f64::from(asked), f64::from(server));
    }

    fn learn_at(&mut self, now: f64, asked: f64, server: f64) {
        let took = (now - asked).max(0.0);
        self.answers.push_back(Answer { took, ahead: server + took / 2.0 - now });
        if self.answers.len() > ANSWERS {
            self.answers.pop_front();
        }
    }

    /// The server's time in ms, by the answer that came the quickest.
    pub fn server(&self) -> Option<f64> {
        let best = self.answers.iter().min_by(|a, b| a.took.total_cmp(&b.took))?;
        Some(self.own() + best.ahead)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quickest_answer_counts() {
        let mut clock = Clock::new();
        assert!(clock.server().is_none());
        clock.learn_at(1080.0, 1000.0, 51_070.0);
        clock.learn_at(1504.0, 1500.0, 51_502.0);
        assert!((clock.server().unwrap() - clock.own() - 50_000.0).abs() < 1.0);
    }
}
