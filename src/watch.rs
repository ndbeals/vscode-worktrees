//! The async watch loop.

use std::time::Duration;

use smol::channel::Receiver;
use tracing::{debug, trace};

use crate::app::report_sync;
use crate::folders::Synced;
use crate::output::{self, Event};
use crate::sync::{Gone, SyncError};

#[derive(Clone, Copy)]
pub struct Timing {
    /// How long to wait after a sync before the next one.
    pub interval: Duration,
    /// How long to wait before checking again for a missing workspace file.
    pub recheck: Duration,
}

pub const TIMING: Timing = Timing {
    interval: Duration::from_secs(30),
    recheck: Duration::from_secs(1),
};

/// Syncs now, then keeps syncing until `stop` gets a message. Fails if the first sync does, or if
/// the workspace file or the root is deleted.
pub async fn watch<S>(sync: S, stop: Receiver<()>, timing: Timing) -> Result<(), SyncError>
where
    S: Fn() -> Result<Synced, SyncError> + Clone + Send + 'static,
{
    // Never race a sync against `stop`, so that it always finishes.
    let run_sync = || async {
        debug!("sync started");
        let result = smol::unblock(sync.clone()).await;
        let label = match &result {
            Ok(synced) if synced.changed() => "changed",
            Ok(_) => "unchanged",
            Err(SyncError::Failed(_)) => "failed",
            Err(SyncError::Gone(_)) => "missing",
        };
        debug!(result = label, "sync finished");
        result
    };

    report_sync(run_sync().await?);

    let mut failing = false;
    loop {
        if stopped_during(timing.interval, &stop).await {
            return Ok(());
        }
        let mut result = run_sync().await;
        if let Err(SyncError::Gone(Gone::File(_))) = result {
            // Some programs briefly remove a file while saving it.
            if stopped_during(timing.recheck, &stop).await {
                return Ok(());
            }
            trace!("checking again for the workspace file");
            result = run_sync().await;
        }
        match result {
            Ok(synced) => {
                if failing {
                    output::event(&Event::Recovered);
                }
                failing = false;
                report_sync(synced);
            }
            Err(SyncError::Failed(error)) => {
                failing = true;
                output::warn(error.wrap_err("sync failed, will try again"));
            }
            Err(error @ SyncError::Gone(_)) => return Err(error),
        }
    }
}

/// Waits for `time`, or until `stop` gets a message. Returns whether it did.
async fn stopped_during(time: Duration, stop: &Receiver<()>) -> bool {
    let stopped = async {
        // This only fails if nothing can send a message any more, so stop then too.
        let _ = stop.recv().await;
        true
    };
    let timed_out = async {
        smol::Timer::after(time).await;
        false
    };
    // `or` checks its first future first, so stopping wins if both are ready.
    smol::future::or(stopped, timed_out).await
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use miette::{Report, diagnostic};
    use serde_json::{Value, json};

    use super::*;
    use crate::logging::capture;
    use crate::output::Line;
    use crate::report::value;

    const FAST: Timing = Timing {
        interval: Duration::from_millis(1),
        recheck: Duration::from_millis(1),
    };

    type Outcome = Result<Synced, SyncError>;

    /// Plays back `outcomes`, then stops. Also returns how many of them were used.
    fn run(outcomes: Vec<Outcome>) -> (Result<(), SyncError>, Vec<Line>, usize) {
        let total = outcomes.len();
        let queue = Arc::new(Mutex::new(VecDeque::from(outcomes)));
        let (send, stop) = smol::channel::bounded(1);
        let sync = {
            let queue = queue.clone();
            move || {
                let mut queue = queue.lock().unwrap();
                let next = queue.pop_front().expect("synced after being told to stop");
                if queue.is_empty() {
                    let _ = send.try_send(());
                }
                next
            }
        };
        let (result, lines) = output::capture(|| smol::block_on(watch(sync, stop, FAST)));
        let used = total - queue.lock().unwrap().len();
        (result, lines, used)
    }

    fn quiet() -> Synced {
        Synced::default()
    }
    fn failed() -> Outcome {
        let error = diagnostic!(
            code = "a::b",
            help = "h",
            labels = vec![miette::LabeledSpan::at(0..1, "here")],
            "bad file"
        );
        Err(SyncError::Failed(Report::from(error).wrap_err("top")))
    }
    fn missing() -> Outcome {
        Err(SyncError::Gone(Gone::File("f".into())))
    }
    /// A failure's JSON report.
    fn details<T: std::fmt::Debug>(result: Result<T, SyncError>) -> Value {
        value(&*Report::from(result.unwrap_err()))
    }
    /// The warning for `failed`.
    fn will_retry() -> Line {
        let mut warning = details(failed());
        warning["message"] = "sync failed, will try again".into();
        warning["causes"] = json!(["top", "bad file"]);
        warning["severity"] = "warning".into();
        Line::Warning(warning)
    }

    #[test]
    fn a_failed_first_sync_exits() {
        for first in [failed, missing] {
            let (result, lines, used) = run(vec![first(), Ok(quiet())]);
            let found = (details(result), lines, used);
            assert_eq!(found, (details(first()), vec![], 1));
        }
    }

    #[test]
    fn every_later_failure_warns_until_syncing_works_again() {
        let (result, lines, _) = run(vec![
            Ok(quiet()),
            failed(),
            failed(),
            Ok(quiet()),
            failed(),
            Ok(quiet()),
        ]);
        let again = || Line::Event(Event::Recovered);
        result.unwrap();
        assert_eq!(
            lines,
            [will_retry(), will_retry(), again(), will_retry(), again()]
        );
    }

    #[test]
    fn a_briefly_missing_file_is_fine_but_a_deleted_one_exits() {
        let (result, lines, used) = run(vec![Ok(quiet()), missing(), Ok(quiet()), Ok(quiet())]);
        result.unwrap();
        assert_eq!((lines, used), (vec![], 4));
        let (result, _, used) = run(vec![Ok(quiet()), missing(), missing(), Ok(quiet())]);
        assert_eq!((details(result), used), (details(missing()), 3));
    }

    #[test]
    fn logs_each_sync_and_recheck() {
        let (_, logs) = capture(|| run(vec![Ok(quiet()), missing(), failed()]));
        for text in [
            "sync started",
            "sync finished result=\"unchanged\"",
            "sync finished result=\"missing\"",
            "sync finished result=\"failed\"",
            "checking again for the workspace file",
        ] {
            assert!(logs.contains(text), "no {text}:\n{logs}");
        }
        assert!(!logs.contains("bad file"), "{logs}");
    }

    #[test]
    fn a_deleted_root_exits() {
        let gone = || Err(SyncError::Gone(Gone::Root("r".into())));
        let (result, _, used) = run(vec![Ok(quiet()), gone(), Ok(quiet())]);
        assert_eq!((details(result), used), (details(gone()), 2));
    }

    #[test]
    fn prints_every_warning_before_the_changes() {
        let synced = || {
            Ok(Synced {
                added: vec!["a".into()],
                warnings: vec![diagnostic!("w").into()],
                ..Synced::default()
            })
        };
        let (_, lines, _) = run(vec![synced(), synced(), failed(), synced()]);
        let warning = || {
            let warning = diagnostic!(severity = miette::Severity::Warning, "w");
            Line::Warning(value(&warning))
        };
        let added = || Line::Event(Event::Added { path: "a".into() });
        assert_eq!(
            lines,
            [
                warning(),
                added(),
                warning(),
                added(),
                will_retry(),
                Line::Event(Event::Recovered),
                warning(),
                added(),
            ]
        );
    }

    #[test]
    fn stopping_lets_a_sync_finish_and_interrupts_the_wait() {
        let finished = Arc::new(AtomicBool::new(false));
        let (send, stop) = smol::channel::bounded(1);
        let sync = {
            let finished = finished.clone();
            move || {
                let _ = send.try_send(());
                std::thread::sleep(Duration::from_millis(50));
                finished.store(true, Ordering::SeqCst);
                Ok(quiet())
            }
        };
        let hour = Timing {
            interval: Duration::from_secs(3600),
            ..FAST
        };
        let started = Instant::now();
        let result = smol::block_on(watch(sync, stop, hour));
        result.unwrap();
        assert!(finished.load(Ordering::SeqCst));
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
