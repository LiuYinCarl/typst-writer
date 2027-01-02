//! The language-server link's state: the live connection plus the
//! bookkeeping that keeps a superseded start attempt from acting.
//!
//! `lsp.rs` drives the I/O (spawning the process, the reconnect timer, the
//! editor providers); every state transition goes through this type, so the
//! link's invariants hold by construction instead of at each call site:
//!
//! - the connection is `Some` exactly while requests can go out
//!   ([`LspLink::is_ready`]); the editors' providers and the diagnostics
//!   routing follow that one fact.
//! - every start attempt carries a token from [`LspLink::open_attempt`],
//!   and results tagged with an older token change nothing (the initialize
//!   result, the event pump, the reconnect timer).
//! - the reconnect budget is spent by [`LspLink::plan_reconnect`] only,
//!   reset by a successful start, and exhausted at once by a spawn failure.
//! - a server exit during a start attempt is remembered and surfaces as
//!   [`AttemptOutcome::ReadyThenExited`] when that attempt completes, so a
//!   dead server is never left reported as ready.

use std::time::Duration;

use tw_lsp::{ClientHandle, LspError};

use super::generation::Generation;
use crate::providers::{ConnectedLsp, LspStatus};

/// Automatic reconnect attempts after a failed or dead start; the wait
/// before each retry doubles from [`LSP_RECONNECT_BACKOFF`].
const LSP_RECONNECT_MAX: u32 = 3;
const LSP_RECONNECT_BACKOFF: Duration = Duration::from_secs(1);

/// The wait before reconnect attempt `used + 1` (0-based), or `None` when
/// the budget is spent and the server is reported unavailable.
fn next_reconnect_delay(used: u32) -> Option<Duration> {
    (used < LSP_RECONNECT_MAX).then(|| LSP_RECONNECT_BACKOFF * (1 << used))
}

/// The language-server link: the live connection and the start-attempt
/// bookkeeping. Owned by [`WorkspaceView`](super::WorkspaceView); the
/// module docs list the invariants its methods keep.
pub(crate) struct LspLink {
    /// The connected server; `Some` exactly while requests can go out.
    connected: Option<ConnectedLsp>,
    /// What the status bar reports about the language server.
    status: LspStatus,
    /// Bumped on every start attempt and every reconnect plan, so a late
    /// `initialize` result, a torn-down connection's exit or a stale
    /// reconnect timer cannot act on a superseded attempt.
    generation: Generation,
    /// Automatic reconnects already spent on the current outage; reset to
    /// zero by every successful connect.
    reconnects_used: u32,
    /// Set when the server exited while a start attempt was still running:
    /// that attempt's result is still applied, but must not end in a ready
    /// state pointing at a dead process.
    saw_exit: bool,
}

/// What [`LspLink::finish_attempt`] did with a start attempt's result.
pub(crate) enum AttemptOutcome {
    /// A newer attempt superseded this one: nothing changed, and the
    /// attempt's client was dropped.
    Superseded,
    /// `initialize` failed; the caller schedules the next reconnect.
    Failed,
    /// The connection is live and reported ready.
    Ready,
    /// The connection is live, but the server exited while the attempt was
    /// in flight; the caller finishes wiring the document and then
    /// schedules the reconnect.
    ReadyThenExited,
}

/// A reconnect armed by [`LspLink::plan_reconnect`]: how long to wait, and
/// the token the timer must still find current when it fires.
pub(crate) struct Reconnect {
    pub(crate) token: u64,
    pub(crate) delay: Duration,
}

impl LspLink {
    /// A link before its first start attempt: the status bar reports the
    /// first attempt as connecting.
    pub(crate) fn new() -> Self {
        Self {
            connected: None,
            status: LspStatus::Connecting { attempt: 1 },
            generation: Generation::default(),
            reconnects_used: 0,
            saw_exit: false,
        }
    }

    /// The live connection, if requests can go out.
    pub(crate) fn connected(&self) -> Option<&ConnectedLsp> {
        self.connected.as_ref()
    }

    /// Whether a server is connected and requests can go out; the editors'
    /// providers and the diagnostics routing follow this.
    pub(crate) fn is_ready(&self) -> bool {
        self.connected.is_some()
    }

    /// What the status bar reports about the language server.
    pub(crate) fn status(&self) -> &LspStatus {
        &self.status
    }

    /// Whether results tagged with `token` still belong to the newest
    /// attempt; older ones were superseded and must do nothing.
    pub(crate) fn is_current(&self, token: u64) -> bool {
        self.generation.is_current(token)
    }

    /// Open a start attempt: every attempt in flight is superseded, and the
    /// status bar reports the attempt number. Returns the token the
    /// attempt's results must carry.
    pub(crate) fn open_attempt(&mut self) -> u64 {
        let token = self.generation.bump();
        // An exit recorded for an older attempt belongs to that attempt; the
        // fresh one must be judged on its own server.
        self.saw_exit = false;
        self.status = LspStatus::Connecting {
            attempt: self.reconnects_used + 1,
        };
        token
    }

    /// The server executable could not be spawned. Retries cannot help, so
    /// the budget is spent at once and the server is reported unavailable.
    pub(crate) fn fail_spawn(&mut self) {
        self.status = LspStatus::Unavailable {
            reason: "未找到 tinymist，补全与诊断不可用",
        };
        self.reconnects_used = LSP_RECONNECT_MAX;
        self.saw_exit = false;
    }

    /// Apply a start attempt's `initialize` outcome when the attempt is
    /// still the newest one. A superseded attempt changes nothing here and
    /// drops its `client`, which shuts that server down.
    pub(crate) fn finish_attempt(
        &mut self,
        token: u64,
        client: ClientHandle,
        outcome: Result<serde_json::Value, LspError>,
    ) -> AttemptOutcome {
        if !self.generation.is_current(token) {
            // A superseded attempt's exit observation must not leak into the
            // newest attempt.
            self.saw_exit = false;
            return AttemptOutcome::Superseded;
        }
        let result = match outcome {
            Ok(result) => result,
            Err(error) => {
                log::warn!("tw-app: tinymist initialize failed: {error}");
                // The failed attempt's exit flag dies with it; the next
                // attempt starts clean.
                self.saw_exit = false;
                return AttemptOutcome::Failed;
            }
        };
        self.connected = Some(ConnectedLsp::from_initialize(client, &result));
        self.status = LspStatus::Ready;
        self.reconnects_used = 0;
        // The server may have died while this attempt was completing (the
        // exit is recorded by `note_exit`); the caller then runs the
        // reconnect path so the dead connection is not left reported as
        // ready.
        if std::mem::take(&mut self.saw_exit) {
            AttemptOutcome::ReadyThenExited
        } else {
            AttemptOutcome::Ready
        }
    }

    /// Record a server exit. Over a live connection the link disconnects at
    /// once and the caller reconnects (`true`); while a start attempt is
    /// still in flight the exit is only remembered, and that attempt's
    /// completion reports [`AttemptOutcome::ReadyThenExited`].
    pub(crate) fn note_exit(&mut self) -> bool {
        if self.connected.take().is_some() {
            self.saw_exit = false;
            return true;
        }
        self.saw_exit = true;
        false
    }

    /// Drop the connected server. The editors stay wired to its client
    /// until the caller clears their providers.
    pub(crate) fn disconnect(&mut self) {
        self.connected = None;
    }

    /// Tear down after the connection died or failed to come up: the
    /// connection is dropped, every attempt in flight is superseded, and
    /// the next reconnect is reserved from the budget. `None` once the
    /// budget is spent, with the server then reported unavailable.
    pub(crate) fn plan_reconnect(&mut self) -> Option<Reconnect> {
        self.disconnect();
        // The exit that prompted this plan (or one recorded while an attempt
        // was in flight) is consumed here: the next attempt must not inherit
        // it and report a fresh server as already exited.
        self.saw_exit = false;
        let token = self.generation.bump();
        let Some(delay) = next_reconnect_delay(self.reconnects_used) else {
            self.status = LspStatus::Unavailable {
                reason: "tinymist 未能启动，已停止重试",
            };
            return None;
        };
        self.reconnects_used += 1;
        self.status = LspStatus::Connecting {
            attempt: self.reconnects_used + 1,
        };
        Some(Reconnect { token, delay })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `cat` as a stand-in server, the same one tw-lsp's own tests use:
    /// it stays up until the last handle drops, which is all the
    /// state-machine tests need from a connection.
    fn cat_config() -> tw_lsp::ClientConfig {
        tw_lsp::ClientConfig {
            server_command: tw_lsp::ServerCommand {
                program: "cat".to_owned(),
                args: Vec::new(),
            },
            stderr: tw_lsp::LspStderr::Null,
            ..tw_lsp::ClientConfig::default()
        }
    }

    /// A live `cat` server pair, or skip the calling test where `cat` is
    /// not installed.
    macro_rules! server {
        () => {
            match tw_lsp::spawn(cat_config()) {
                Ok(pair) => pair,
                Err(_) => {
                    #[allow(clippy::print_stderr)]
                    {
                        eprintln!("skipping: cat is not available");
                    }
                    return;
                }
            }
        };
    }

    /// A handle to a live `cat` server (its event stream dropped).
    macro_rules! client {
        () => {
            (server!()).0
        };
    }

    fn initialize_ok() -> Result<serde_json::Value, LspError> {
        Ok(serde_json::json!({ "capabilities": {} }))
    }

    fn initialize_failed() -> Result<serde_json::Value, LspError> {
        Err(LspError::ConnectionClosed)
    }

    fn connecting(attempt: u32) -> LspStatus {
        LspStatus::Connecting { attempt }
    }

    /// The delay the next reconnect plan arms.
    fn next_delay(link: &mut LspLink) -> Option<Duration> {
        link.plan_reconnect().map(|reconnect| reconnect.delay)
    }

    #[test]
    fn a_new_link_awaits_its_first_attempt() {
        let link = LspLink::new();
        assert!(!link.is_ready());
        assert!(link.connected().is_none());
        assert_eq!(link.status(), &connecting(1));
    }

    #[test]
    fn every_opened_attempt_supersedes_the_earlier_ones() {
        let mut link = LspLink::new();
        let first = link.open_attempt();
        let second = link.open_attempt();
        assert!(link.is_current(second));
        assert!(!link.is_current(first));
        assert_eq!(link.status(), &connecting(1));
    }

    #[test]
    fn a_superseded_attempt_drops_its_client_without_a_trace() {
        let mut link = LspLink::new();
        let first = link.open_attempt();
        let _second = link.open_attempt();
        let (client, events) = server!();
        let outcome = link.finish_attempt(first, client, initialize_failed());
        assert!(matches!(outcome, AttemptOutcome::Superseded));
        assert!(!link.is_ready());
        assert_eq!(
            link.status(),
            &connecting(1),
            "a superseded failure does not count against the budget"
        );
        // The dropped handle closed the server's stdin: `cat` reached EOF
        // and exited.
        let exited = events
            .recv_timeout(Duration::from_secs(5))
            .expect("the superseded server exits");
        assert!(matches!(exited, tw_lsp::LspEvent::Exited(_)));
    }

    #[test]
    fn a_failed_attempt_leaves_the_budget_to_the_reconnect_plan() {
        let mut link = LspLink::new();
        let token = link.open_attempt();
        let outcome = link.finish_attempt(token, client!(), initialize_failed());
        assert!(matches!(outcome, AttemptOutcome::Failed));
        assert!(!link.is_ready());
        assert_eq!(
            link.status(),
            &connecting(1),
            "the failure itself changes nothing"
        );
        assert_eq!(next_delay(&mut link), Some(Duration::from_secs(1)));
        assert_eq!(link.status(), &connecting(2));
    }

    #[test]
    fn a_successful_attempt_connects_and_resets_the_budget() {
        let mut link = LspLink::new();
        assert_eq!(next_delay(&mut link), Some(Duration::from_secs(1)));
        let token = link.open_attempt();
        assert_eq!(link.status(), &connecting(2));
        let outcome = link.finish_attempt(token, client!(), initialize_ok());
        assert!(matches!(outcome, AttemptOutcome::Ready));
        assert!(link.is_ready());
        assert!(link.connected().is_some());
        assert_eq!(link.status(), &LspStatus::Ready);
        // A fresh outage starts over from the first retry.
        assert_eq!(next_delay(&mut link), Some(Duration::from_secs(1)));
    }

    #[test]
    fn an_exit_during_the_start_surfaces_when_the_attempt_completes() {
        let mut link = LspLink::new();
        let token = link.open_attempt();
        assert!(!link.note_exit(), "nothing live to reconnect yet");
        let outcome = link.finish_attempt(token, client!(), initialize_ok());
        assert!(matches!(outcome, AttemptOutcome::ReadyThenExited));
        // The connection is applied so the caller can wire the document
        // before it tears the dead server down.
        assert!(link.is_ready());
        // The exit is consumed: the next start is judged on its own.
        let token = link.open_attempt();
        let outcome = link.finish_attempt(token, client!(), initialize_ok());
        assert!(matches!(outcome, AttemptOutcome::Ready));
    }

    #[test]
    fn an_exit_over_a_live_connection_asks_for_a_reconnect_at_once() {
        let mut link = LspLink::new();
        let token = link.open_attempt();
        link.finish_attempt(token, client!(), initialize_ok());
        assert!(link.note_exit());
        assert!(!link.is_ready(), "the dead connection is not left behind");
    }

    #[test]
    fn an_exit_from_a_superseded_attempt_does_not_poison_the_next_one() {
        let mut link = LspLink::new();
        let first = link.open_attempt();
        assert!(!link.note_exit(), "the exit is recorded while starting");
        // A fresh attempt supersedes the first one; its recorded exit belongs
        // to the superseded attempt and must not mark the new server dead.
        let second = link.open_attempt();
        let outcome = link.finish_attempt(first, client!(), initialize_ok());
        assert!(matches!(outcome, AttemptOutcome::Superseded));
        let outcome = link.finish_attempt(second, client!(), initialize_ok());
        assert!(
            matches!(outcome, AttemptOutcome::Ready),
            "the new attempt is not reported as exited"
        );
        assert!(link.is_ready());
    }

    #[test]
    fn a_failed_attempt_consumes_the_exit_it_recorded() {
        let mut link = LspLink::new();
        let token = link.open_attempt();
        let _ = link.note_exit();
        let outcome = link.finish_attempt(token, client!(), initialize_failed());
        assert!(matches!(outcome, AttemptOutcome::Failed));
        let token = link.open_attempt();
        let outcome = link.finish_attempt(token, client!(), initialize_ok());
        assert!(
            matches!(outcome, AttemptOutcome::Ready),
            "a failed attempt's exit does not leak into the next attempt"
        );
    }

    #[test]
    fn a_reconnect_plan_consumes_the_exit_that_triggered_it() {
        let mut link = LspLink::new();
        let token = link.open_attempt();
        let _ = link.note_exit();
        assert!(
            link.plan_reconnect().is_some(),
            "a reconnect is planned from the recorded exit"
        );
        // The superseded attempt finishing late changes nothing, even if it
        // would have looked like a ready-then-exited result.
        let outcome = link.finish_attempt(token, client!(), initialize_ok());
        assert!(matches!(outcome, AttemptOutcome::Superseded));
        let token = link.open_attempt();
        let outcome = link.finish_attempt(token, client!(), initialize_ok());
        assert!(
            matches!(outcome, AttemptOutcome::Ready),
            "the planned attempt starts with a clean exit flag"
        );
    }

    #[test]
    fn reconnect_plans_double_the_wait_and_stop_at_the_budget() {
        let mut link = LspLink::new();
        let mut previous = None;
        for (secs, attempt) in [(1u64, 2u32), (2, 3), (4, 4)] {
            let reconnect = link.plan_reconnect().expect("budget left");
            assert_eq!(reconnect.delay, Duration::from_secs(secs));
            assert!(link.is_current(reconnect.token));
            if let Some(previous) = previous {
                assert!(
                    !link.is_current(previous),
                    "each plan supersedes the timers armed before it"
                );
            }
            previous = Some(reconnect.token);
            assert_eq!(link.status(), &connecting(attempt));
        }
        assert!(link.plan_reconnect().is_none(), "budget spent");
        assert_eq!(
            link.status(),
            &LspStatus::Unavailable {
                reason: "tinymist 未能启动，已停止重试"
            }
        );
    }

    #[test]
    fn a_spawn_failure_spends_the_budget_at_once() {
        let mut link = LspLink::new();
        link.fail_spawn();
        assert_eq!(
            link.status(),
            &LspStatus::Unavailable {
                reason: "未找到 tinymist，补全与诊断不可用"
            }
        );
        assert!(
            link.plan_reconnect().is_none(),
            "no retry can help a missing executable"
        );
    }

    /// The reconnect waits double per attempt (1 s, 2 s, 4 s) and stop at
    /// the budget, which is what turns a permanently missing server into a
    /// finite number of tries.
    #[test]
    fn reconnect_backoff_doubles_and_stops_at_the_budget() {
        assert_eq!(next_reconnect_delay(0), Some(Duration::from_secs(1)));
        assert_eq!(next_reconnect_delay(1), Some(Duration::from_secs(2)));
        assert_eq!(next_reconnect_delay(2), Some(Duration::from_secs(4)));
        assert_eq!(next_reconnect_delay(3), None, "budget spent");
        assert_eq!(next_reconnect_delay(9), None);
    }
}
