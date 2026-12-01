//! The async watch loop.

use std::time::Duration;

use smol::channel::Receiver;
use tracing::{debug, trace};

use crate::app::report;
use crate::error::AppError;
use crate::folders::Synced;
use crate::output::{Event, Line};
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
pub async fn watch<S>(
    sync: S,
    stop: Receiver<()>,
    timing: Timing,
    print: &mut dyn FnMut(Line),
) -> Result<(), SyncError>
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

    let mut warnings = Vec::new();
    show(run_sync().await?, &mut warnings, print);

    let mut last_failure = None;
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
                if last_failure.take().is_some() {
                    print(Line::Event(Event::Recovered));
                }
                show(synced, &mut warnings, print);
            }
            Err(SyncError::Failed(error)) => {
                if last_failure.as_ref() != Some(&error) {
                    last_failure = Some(error.clone());
                    print(Line::Warning(error.context("sync failed, will try again")));
                }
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

/// Prints a sync's changes, and any warnings that weren't in `warnings`, the last successful
/// sync's. Then saves its warnings there.
fn show(synced: Synced, warnings: &mut Vec<AppError>, print: &mut dyn FnMut(Line)) {
    for warning in &synced.warnings {
        if !warnings.contains(warning) {
            print(Line::Warning(warning.clone()));
        }
    }
    report(&synced, print);
    *warnings = synced.warnings;
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use super::*;
    use crate::logging::capture;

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
        let mut lines = vec![];
        let result = smol::block_on(watch(sync, stop, FAST, &mut |line| lines.push(line)));
        let used = total - queue.lock().unwrap().len();
        (result, lines, used)
    }

    fn quiet() -> Outcome {
        Ok(Synced::default())
    }
    fn failed() -> Outcome {
        Err(SyncError::Failed(AppError::new("bad file")))
    }
    fn missing() -> Outcome {
        Err(SyncError::Gone(Gone::File("f".into())))
    }
    /// The warning for `failed`.
    fn will_retry() -> Line {
        Line::Warning(AppError::new("bad file").context("sync failed, will try again"))
    }
    fn warned(text: &str) -> Outcome {
        Ok(Synced {
            warnings: vec![AppError::new(text)],
            ..Synced::default()
        })
    }

    #[test]
    fn a_failed_first_sync_exits() {
        for first in [failed(), missing()] {
            let (result, lines, used) = run(vec![first.clone(), quiet()]);
            assert_eq!((result, lines, used), (first.map(|_| ()), vec![], 1));
        }
    }

    #[test]
    fn later_failures_warn_once_then_say_when_syncing_works_again() {
        let (result, lines, _) = run(vec![
            quiet(),
            failed(),
            failed(),
            quiet(),
            failed(),
            quiet(),
        ]);
        let warning = will_retry();
        let again = Line::Event(Event::Recovered);
        assert_eq!(result, Ok(()));
        assert_eq!(lines, [warning.clone(), again.clone(), warning, again]);
    }

    #[test]
    fn a_briefly_missing_file_is_fine_but_a_deleted_one_exits() {
        assert_eq!(
            run(vec![quiet(), missing(), quiet(), quiet()]),
            (Ok(()), vec![], 4)
        );
        let (result, _, used) = run(vec![quiet(), missing(), missing(), quiet()]);
        assert_eq!((result, used), (missing().map(|_| ()), 3));
    }

    #[test]
    fn logs_each_sync_and_recheck() {
        let (_, logs) = capture(|| run(vec![quiet(), missing(), failed()]));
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
        let gone = SyncError::Gone(Gone::Root("r".into()));
        let (result, _, used) = run(vec![quiet(), Err(gone.clone()), quiet()]);
        assert_eq!((result, used), (Err(gone), 2));
    }

    #[test]
    fn prints_changes_and_only_new_warnings() {
        let added = Ok(Synced {
            added: vec!["a".into()],
            ..Synced::default()
        });
        let (_, lines, _) = run(vec![
            added,
            warned("w"),
            warned("w"),
            failed(),
            warned("w"),
            quiet(),
            warned("w"),
        ]);
        let warning = Line::Warning(AppError::new("w"));
        assert_eq!(
            lines,
            [
                Line::Event(Event::Added { path: "a".into() }),
                warning.clone(),
                will_retry(),
                Line::Event(Event::Recovered),
                warning,
            ]
        );
    }

    #[test]
    fn a_different_cause_is_reported_again() {
        let error = |cause: &str| AppError::new(cause).context("bad file").code("a::b");
        let failed = |cause: &str| Err(SyncError::Failed(error(cause)));
        let (_, lines, _) = run(vec![
            quiet(),
            failed("one"),
            failed("one"),
            failed("two"),
            quiet(),
        ]);
        let expected =
            |cause: &str| Line::Warning(error(cause).context("sync failed, will try again"));
        assert_eq!(
            lines,
            [
                expected("one"),
                expected("two"),
                Line::Event(Event::Recovered)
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
                quiet()
            }
        };
        let hour = Timing {
            interval: Duration::from_secs(3600),
            ..FAST
        };
        let started = Instant::now();
        assert_eq!(smol::block_on(watch(sync, stop, hour, &mut |_| {})), Ok(()));
        assert!(finished.load(Ordering::SeqCst));
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
