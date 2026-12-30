//! Escalating, jittered retry delays.
//!
//! Port of `Backoff.swift`. Each delay lands in `[step * (1 - jitter), step]`,
//! so a fleet of phones does not retry in lockstep after a host restart.

/// An escalating, jittered retry schedule.
#[derive(Clone, Debug)]
pub struct Backoff {
    steps: Vec<f64>,
    jitter: f64,
    attempt: usize,
}

impl Backoff {
    /// DSH's own schedule: 0.5s doubling to a 10s ceiling, with 50% jitter.
    pub fn standard() -> Self {
        Self::new(vec![0.5, 1.0, 2.0, 4.0, 8.0, 10.0], 0.5)
    }

    /// `jitter` is clamped into `[0, 0.99]`. An empty schedule is a programmer
    /// error, matching the Swift precondition.
    pub fn new(steps: Vec<f64>, jitter: f64) -> Self {
        assert!(
            !steps.is_empty(),
            "a backoff schedule needs at least one step"
        );
        Self {
            steps,
            jitter: jitter.clamp(0.0, 0.99),
            attempt: 0,
        }
    }

    pub fn steps(&self) -> &[f64] {
        &self.steps
    }

    pub fn jitter(&self) -> f64 {
        self.jitter
    }

    /// The delay before the next attempt, in seconds, and advance the schedule.
    ///
    /// `random` supplies a value in `[0, 1)`. The result never exceeds the
    /// nominal step when `random` stays below 1.
    pub fn next_delay(&mut self, mut random: impl FnMut() -> f64) -> f64 {
        let step = self.steps[self.attempt.min(self.steps.len() - 1)];
        self.attempt += 1;
        let floor = step * (1.0 - self.jitter);
        floor + (step - floor) * random()
    }

    pub fn reset(&mut self) {
        self.attempt = 0;
    }

    pub fn attempts(&self) -> usize {
        self.attempt
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escalation() {
        let mut backoff = Backoff::new(vec![0.5, 1.0, 2.0], 0.0);
        assert_eq!(backoff.next_delay(|| 0.5), 0.5);
        assert_eq!(backoff.next_delay(|| 0.5), 1.0);
        assert_eq!(backoff.next_delay(|| 0.5), 2.0);
        assert_eq!(backoff.next_delay(|| 0.5), 2.0);
        assert_eq!(backoff.next_delay(|| 0.5), 2.0);
    }

    #[test]
    fn jitter_bounds() {
        let mut backoff = Backoff::new(vec![10.0], 0.5);
        assert_eq!(backoff.next_delay(|| 0.0), 5.0);
        assert_eq!(backoff.next_delay(|| 0.5), 7.5);
        assert!(backoff.next_delay(|| 0.999) <= 10.0);
    }

    #[test]
    fn jitter_varies() {
        let mut backoff = Backoff::new(vec![10.0], 0.5);
        let mut values = Vec::new();
        for index in 0..20 {
            let sample = (index as f64) / 20.0;
            values.push(backoff.next_delay(|| sample));
        }
        values.sort_by(f64::total_cmp);
        values.dedup();
        assert!(values.len() > 1);
    }

    #[test]
    fn reset_returns_to_the_first_step() {
        let mut backoff = Backoff::new(vec![0.5, 1.0, 2.0], 0.0);
        let _ = backoff.next_delay(|| 0.0);
        let _ = backoff.next_delay(|| 0.0);
        assert_eq!(backoff.attempts(), 2);
        backoff.reset();
        assert_eq!(backoff.attempts(), 0);
        assert_eq!(backoff.next_delay(|| 0.0), 0.5);
    }

    #[test]
    fn clamps_jitter() {
        let mut over = Backoff::new(vec![10.0], 5.0);
        assert!(over.next_delay(|| 0.0) > 0.0);
        let mut negative = Backoff::new(vec![10.0], -1.0);
        assert_eq!(negative.next_delay(|| 0.5), 10.0);
    }

    #[test]
    fn standard_schedule_is_the_dsh_steps() {
        let backoff = Backoff::standard();
        assert_eq!(backoff.steps(), &[0.5, 1.0, 2.0, 4.0, 8.0, 10.0]);
        assert_eq!(backoff.jitter(), 0.5);
    }
}
