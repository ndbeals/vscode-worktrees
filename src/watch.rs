//! The async watch loop.

use std::future::Future;
use std::time::Duration;

use smol::Timer;
use smol::channel::Receiver;
use tracing::{debug, trace};

use crate::app::report_sync;
use crate::ui::event::Event;
use crate::ui::output;
use crate::workspace::folders::Synced;
use crate::workspace::sync::{Gone, SyncError};

#[derive(Clone, Copy)]
pub struct Timing {
    /// The longest time to wait after a sync before the next one.
    pub interval: Duration,
    /// How long to wait after git's data changes, so that git can finish writing it. Other changes
    /// in that time don't need their own sync.
    pub settle: Duration,
    /// How long to wait before checking again for a missing workspace file.
    pub recheck: Duration,
}

/// The real waits, with the given longest wait between syncs.
pub fn timing(interval: Duration) -> Timing {
    Timing {
        interval,
        settle: Duration::from_millis(500),
        recheck: Duration::from_secs(1),
    }
}

/// Syncs now, then when `changes` gets a message and at least every `timing.interval`, until
/// `stop` gets one. Fails if the first sync does, or if the workspace file or the root is deleted.
pub async fn watch<S>(
    mut sync: S,
    changes: Receiver<()>,
    stop: Receiver<()>,
    timing: Timing,
) -> Result<(), SyncError>
where
    S: FnMut() -> Result<Synced, SyncError>,
{
    // This isn't async, so a sync always finishes before `stop` is checked.
    let mut run_sync = || {
        debug!("sync started");
        let result = sync();
        let label = match &result {
            Ok(synced) if synced.changed() => "changed",
            Ok(_) => "unchanged",
            Err(SyncError::Failed(_)) => "failed",
            Err(SyncError::Gone(_)) => "missing",
        };
        debug!(result = label, "sync finished");
        result
    };

    report_sync(run_sync()?);

    // Failed syncs in a row.
    let mut failures = 0;
    loop {
        if stopped_during(next_sync(&changes, timing), &stop).await {
            return Ok(());
        }
        let mut result = run_sync();
        if let Err(SyncError::Gone(Gone::File(_))) = result {
            // Some programs briefly remove a file while saving it.
            if stopped_during(Timer::after(timing.recheck), &stop).await {
                return Ok(());
            }
            trace!("checking again for the workspace file");
            result = run_sync();
        }
        match result {
            Ok(synced) => {
                if failures > 0 {
                    output::event(&Event::Recovered { failures });
                }
                failures = 0;
                report_sync(synced);
            }
            Err(SyncError::Failed(error)) => {
                failures += 1;
                output::warn(error.wrap_err("sync failed, will try again"));
            }
            Err(error @ SyncError::Gone(_)) => return Err(error),
        }
    }
}

/// Waits until it's time to sync again.
async fn next_sync(changes: &Receiver<()>, timing: Timing) {
    let changed = async {
        if changes.recv().await.is_err() {
            // Nothing can send a message any more, so leave it to the timer.
            smol::future::pending::<()>().await;
        }
        true
    };
    let timed_out = async {
        Timer::after(timing.interval).await;
        false
    };
    if smol::future::or(changed, timed_out).await {
        debug!("git data changed");
        Timer::after(timing.settle).await;
    }
    // The next sync sees every change so far. Later ones still get their own.
    let _ = changes.try_recv();
}

/// Waits for `wait`, or until `stop` gets a message. Returns whether it did.
async fn stopped_during(wait: impl Future, stop: &Receiver<()>) -> bool {
    let stopped = async {
        // This only fails if nothing can send a message any more, so stop then too.
        let _ = stop.recv().await;
        true
    };
    let finished = async {
        wait.await;
        false
    };
    // `or` checks its first future first, so stopping wins if both are ready.
    smol::future::or(stopped, finished).await
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use miette::{Report, diagnostic};
    use serde_json::{Value, json};

    use super::*;
    use crate::ui::event::Entry;
    use crate::ui::logging::capture;
    use crate::ui::output::Line;
    use crate::ui::report::value;

    const FAST: Timing = Timing {
        interval: Duration::from_millis(1),
        settle: Duration::from_millis(1),
        recheck: Duration::from_millis(1),
    };
    /// Only syncs again if something changes.
    const HOUR: Timing = Timing {
        interval: Duration::from_secs(3600),
        ..FAST
    };

    type Outcome = Result<Synced, SyncError>;

    /// For tests where nothing changes. It's closed, so this also checks that the timer still works.
    fn no_changes() -> Receiver<()> {
        smol::channel::bounded(1).1
    }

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
        let (result, lines) =
            output::capture(|| smol::block_on(watch(sync, no_changes(), stop, FAST)));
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

    fn recovered(failures: usize) -> Line {
        Line::Event(Event::Recovered { failures })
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
        result.unwrap();
        assert_eq!(
            lines,
            [
                will_retry(),
                will_retry(),
                recovered(2),
                will_retry(),
                recovered(1)
            ]
        );
    }

    #[test]
    fn checking_again_for_a_missing_file_does_not_count_twice() {
        let (result, lines, _) = run(vec![
            Ok(quiet()),
            failed(),
            missing(),
            failed(),
            missing(),
            Ok(quiet()),
            Ok(quiet()),
        ]);
        result.unwrap();
        assert_eq!(lines, [will_retry(), will_retry(), recovered(2)]);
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
        let entry = || Entry {
            path: "a".into(),
            branch: Some("b".into()),
        };
        let synced = || {
            Ok(Synced {
                added: vec![entry()],
                warnings: vec![diagnostic!("w").into()],
                ..Synced::default()
            })
        };
        let (_, lines, _) = run(vec![synced(), synced(), failed(), synced()]);
        let warning = || {
            let warning = diagnostic!(severity = miette::Severity::Warning, "w");
            Line::Warning(value(&warning))
        };
        let added = || Line::Event(Event::Added { entry: entry() });
        assert_eq!(
            lines,
            [
                warning(),
                added(),
                warning(),
                added(),
                will_retry(),
                recovered(1),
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
        let started = Instant::now();
        let result = smol::block_on(watch(sync, no_changes(), stop, HOUR));
        result.unwrap();
        assert!(finished.load(Ordering::SeqCst));
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn the_longest_interval_still_stops() {
        let (send, stop) = smol::channel::bounded(1);
        let syncs = Arc::new(AtomicUsize::new(0));
        let sync = {
            let syncs = syncs.clone();
            move || {
                syncs.fetch_add(1, Ordering::SeqCst);
                let send = send.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(50));
                    let _ = send.try_send(());
                });
                Ok(quiet())
            }
        };
        let started = Instant::now();
        let timing = timing(Duration::from_secs(u32::MAX.into()));
        smol::block_on(watch(sync, no_changes(), stop, timing)).unwrap();
        assert_eq!(syncs.load(Ordering::SeqCst), 1);
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn a_change_syncs_once_it_settles_even_if_it_came_during_a_sync() {
        let settle = Duration::from_millis(100);
        let syncs = Arc::new(AtomicUsize::new(0));
        let (change, changes) = smol::channel::bounded(1);
        let (send, stop) = smol::channel::bounded(1);
        let sync = {
            let syncs = syncs.clone();
            move || {
                // The first two syncs each see a change, so there's one more after each of them.
                if syncs.fetch_add(1, Ordering::SeqCst) < 2 {
                    let _ = change.try_send(());
                } else {
                    let _ = send.try_send(());
                }
                Ok(quiet())
            }
        };
        let started = Instant::now();
        let timing = Timing { settle, ..HOUR };
        smol::block_on(watch(sync, changes, stop, timing)).unwrap();
        assert_eq!(syncs.load(Ordering::SeqCst), 3);
        assert!(started.elapsed() >= settle * 2);
    }

    #[test]
    fn changes_while_settling_do_not_get_their_own_sync() {
        let (change, changes) = smol::channel::bounded(1);
        change.try_send(()).unwrap();
        let timing = Timing {
            settle: Duration::from_millis(100),
            ..HOUR
        };
        smol::block_on(async {
            let more = async {
                Timer::after(Duration::from_millis(20)).await;
                change.try_send(()).unwrap();
            };
            smol::future::zip(next_sync(&changes, timing), more).await;
        });
        assert!(changes.is_empty());
    }
}
