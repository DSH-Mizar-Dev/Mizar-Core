//! Pure link-watchdog decision.
//!
//! Port of the rules in `LinkWatchdogCoordinator`. The coordinator owns the
//! sleep and the socket. This type owns the miss count and the drop decision:
//! one unanswered probe on a local route, two on any other route, a 5s period,
//! and a 3s probe deadline. `stop` is what clears a partial miss sequence.

/// Period between probes.
pub const INTERVAL_MS: u64 = 5_000;
/// Deadline for one ping.
pub const PROBE_TIMEOUT_MS: u64 = 3_000;
/// Log line the shell records when it drops the socket.
pub const DROP_LOG: &str = "link watchdog: the link stopped answering; dropping the socket";

/// What a probe result means for the socket the loop is watching.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeDisposition {
    /// The answer still belongs to the current socket and it answered.
    Continue,
    /// The answer arrived for a socket that is no longer current, or the tick
    /// gate closed. Misses are left as they are. The loop has ended.
    Ignored,
    /// The miss budget is spent. The shell drops that socket and logs [`DROP_LOG`].
    Drop,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LinkWatchdog {
    misses: u32,
    running: bool,
}

impl LinkWatchdog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn miss_count(&self) -> u32 {
        self.misses
    }

    pub fn misses_needed(local_route: bool) -> u32 {
        if local_route {
            1
        } else {
            2
        }
    }

    /// Replace the watchdog for the current socket. Returns whether it started.
    pub fn start(&mut self, app_active: bool, has_connection: bool) -> bool {
        self.stop();
        if app_active && has_connection {
            self.running = true;
            true
        } else {
            false
        }
    }

    /// Stop the current watchdog and forget any partial miss sequence.
    pub fn stop(&mut self) {
        self.running = false;
        self.misses = 0;
    }

    /// Whether this tick should send a probe.
    ///
    /// A closed gate ends the loop and leaves the miss count for `stop` to clear.
    pub fn tick_gate(
        &mut self,
        app_active: bool,
        reconnecting: bool,
        has_connection: bool,
    ) -> bool {
        if app_active && !reconnecting && has_connection {
            return true;
        }
        self.running = false;
        false
    }

    /// Record one probe that was issued for `still_current`.
    pub fn on_probe(
        &mut self,
        still_current: bool,
        answered: bool,
        local_route: bool,
    ) -> ProbeDisposition {
        if !still_current {
            self.running = false;
            return ProbeDisposition::Ignored;
        }
        if answered {
            self.misses = 0;
            return ProbeDisposition::Continue;
        }
        self.misses += 1;
        if self.misses >= Self::misses_needed(local_route) {
            self.misses = 0;
            self.running = false;
            ProbeDisposition::Drop
        } else {
            ProbeDisposition::Continue
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_only_while_the_app_is_active_and_a_socket_exists() {
        let mut watchdog = LinkWatchdog::new();
        assert!(!watchdog.start(false, true));
        assert!(!watchdog.is_running());
        assert!(watchdog.start(true, true));
        assert!(watchdog.is_running());
        assert_eq!(INTERVAL_MS, 5_000);
        assert_eq!(PROBE_TIMEOUT_MS, 3_000);
        watchdog.stop();
        assert!(!watchdog.is_running());
    }

    #[test]
    fn local_link_drops_after_one_miss() {
        let mut watchdog = LinkWatchdog::new();
        assert!(watchdog.start(true, true));
        assert!(watchdog.tick_gate(true, false, true));
        assert_eq!(watchdog.on_probe(true, false, true), ProbeDisposition::Drop);
        assert_eq!(watchdog.miss_count(), 0);
        assert!(!watchdog.is_running());
    }

    #[test]
    fn relay_resets_on_an_answer_and_drops_after_two_misses() {
        let mut watchdog = LinkWatchdog::new();
        assert!(watchdog.start(true, true));
        assert_eq!(
            watchdog.on_probe(true, false, false),
            ProbeDisposition::Continue
        );
        assert_eq!(watchdog.miss_count(), 1);
        assert_eq!(
            watchdog.on_probe(true, true, false),
            ProbeDisposition::Continue
        );
        assert_eq!(watchdog.miss_count(), 0);
        assert_eq!(
            watchdog.on_probe(true, false, false),
            ProbeDisposition::Continue
        );
        assert_eq!(watchdog.miss_count(), 1);
        assert_eq!(
            watchdog.on_probe(true, false, false),
            ProbeDisposition::Drop
        );
        assert_eq!(watchdog.miss_count(), 0);
    }

    #[test]
    fn a_late_miss_for_a_replaced_connection_is_ignored() {
        let mut watchdog = LinkWatchdog::new();
        assert!(watchdog.start(true, true));
        assert_eq!(
            watchdog.on_probe(false, false, true),
            ProbeDisposition::Ignored
        );
        assert_eq!(watchdog.miss_count(), 0);
        assert!(!watchdog.is_running());
    }

    #[test]
    fn stop_clears_partial_misses() {
        let mut watchdog = LinkWatchdog::new();
        assert!(watchdog.start(true, true));
        assert_eq!(
            watchdog.on_probe(true, false, false),
            ProbeDisposition::Continue
        );
        assert_eq!(watchdog.miss_count(), 1);
        watchdog.stop();
        assert!(!watchdog.is_running());
        assert_eq!(watchdog.miss_count(), 0);
        assert!(watchdog.start(true, true));
        assert_eq!(watchdog.miss_count(), 0);
    }

    #[test]
    fn an_inactive_or_reconnecting_tick_ends_the_loop() {
        let mut watchdog = LinkWatchdog::new();
        assert!(watchdog.start(true, true));
        let _ = watchdog.on_probe(true, false, false);
        assert!(!watchdog.tick_gate(false, false, true));
        assert!(!watchdog.is_running());
        assert_eq!(watchdog.miss_count(), 1);
        watchdog.stop();
        assert_eq!(watchdog.miss_count(), 0);

        assert!(watchdog.start(true, true));
        assert!(!watchdog.tick_gate(true, true, true));
        assert!(!watchdog.start(true, false));
    }
}
