#![cfg(not(target_arch = "wasm32"))]

use rune_runtime::service_supervisor::{run_interval, FailurePolicy, Supervisor, TaskOutcome};
use std::{
    future::pending,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::sync::oneshot;

#[tokio::test]
async fn reports_success_failure_and_panic_with_each_tasks_policy() {
    assert_eq!(FailurePolicy::default(), FailurePolicy::StopService);
    let mut supervisor = Supervisor::new();
    supervisor
        .spawn("success", FailurePolicy::StopService, |_| async { Ok(()) })
        .unwrap();
    supervisor
        .spawn("failure", FailurePolicy::ReportAndContinue, |_| async {
            anyhow::bail!("worker failed")
        })
        .unwrap();
    supervisor
        .spawn("panic", FailurePolicy::StopService, |_| async {
            panic!("panic details need not be returned in events")
        })
        .unwrap();
    let mut events = Vec::new();
    for _ in 0..3 {
        events.push(
            tokio::time::timeout(Duration::from_secs(2), supervisor.next_event())
                .await
                .unwrap(),
        );
    }
    let success = events.iter().find(|e| e.name == "success").unwrap();
    assert!(matches!(success.outcome, TaskOutcome::Completed));
    let failure = events.iter().find(|e| e.name == "failure").unwrap();
    assert_eq!(failure.policy, FailurePolicy::ReportAndContinue);
    assert!(
        matches!(&failure.outcome, TaskOutcome::Failed(error) if error.to_string() == "worker failed")
    );
    let panic = events.iter().find(|e| e.name == "panic").unwrap();
    assert_eq!(panic.policy, FailurePolicy::StopService);
    assert!(matches!(panic.outcome, TaskOutcome::Panicked));
    assert!(
        tokio::time::timeout(Duration::from_millis(20), supervisor.next_event())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn cancelled_wait_preserves_events_and_names_can_be_reused_after_completion() {
    let mut supervisor = Supervisor::new();
    let (release, wait) = oneshot::channel();
    supervisor
        .spawn("worker", FailurePolicy::StopService, |_| async {
            wait.await?;
            Ok(())
        })
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(20), supervisor.next_event())
            .await
            .is_err()
    );
    release.send(()).unwrap();
    let event = supervisor.next_event().await;
    assert!(matches!(event.outcome, TaskOutcome::Completed));
    supervisor
        .spawn("worker", FailurePolicy::StopService, |_| async { Ok(()) })
        .unwrap();
    assert!(matches!(
        supervisor.next_event().await.outcome,
        TaskOutcome::Completed
    ));
}

#[tokio::test]
async fn worker_factory_panic_is_reported() {
    let mut supervisor = Supervisor::new();
    supervisor
        .spawn(
            "factory",
            FailurePolicy::StopService,
            |_| -> std::future::Ready<anyhow::Result<()>> { panic!("factory failed") },
        )
        .unwrap();
    let event = supervisor.next_event().await;
    assert_eq!(event.name, "factory");
    assert!(matches!(event.outcome, TaskOutcome::Panicked));
}

#[tokio::test]
async fn interval_waits_for_each_run_and_shuts_down_between_runs() {
    let mut supervisor = Supervisor::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed_calls = calls.clone();
    let (started, waiting) = oneshot::channel();
    let (release, completion) = oneshot::channel();
    let mut started = Some(started);
    let mut completion = Some(completion);
    supervisor
        .spawn(
            "interval",
            FailurePolicy::default(),
            move |stop| async move {
                run_interval(stop, Duration::from_millis(10), move |_| {
                    let calls = calls.clone();
                    let started = started.take();
                    let completion = completion.take();
                    async move {
                        calls.fetch_add(1, Ordering::SeqCst);
                        if let Some(started) = started {
                            started.send(()).unwrap();
                        }
                        if let Some(completion) = completion {
                            completion.await?;
                        }
                        Ok(())
                    }
                })
                .await
            },
        )
        .unwrap();
    waiting.await.unwrap();
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert_eq!(observed_calls.load(Ordering::SeqCst), 1);
    let shutdown = tokio::spawn(supervisor.shutdown(Duration::from_secs(2)));
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(!shutdown.is_finished());
    release.send(()).unwrap();
    let events = shutdown.await.unwrap();
    assert!(matches!(events[0].outcome, TaskOutcome::Completed));
    assert_eq!(observed_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn interval_propagates_errors_and_rejects_zero_delay() {
    let mut supervisor = Supervisor::new();
    supervisor
        .spawn("bad-delay", FailurePolicy::default(), |stop| async move {
            run_interval(stop, Duration::ZERO, |_| async { Ok(()) }).await
        })
        .unwrap();
    supervisor
        .spawn("failed-run", FailurePolicy::default(), |stop| async move {
            run_interval(stop, Duration::from_millis(1), |_| async {
                anyhow::bail!("run failed")
            })
            .await
        })
        .unwrap();
    let first = supervisor.next_event().await;
    let second = supervisor.next_event().await;
    for event in [first, second] {
        let TaskOutcome::Failed(error) = event.outcome else {
            panic!("expected failure")
        };
        match event.name.as_str() {
            "bad-delay" => assert!(error.to_string().contains("greater than zero")),
            "failed-run" => assert_eq!(error.to_string(), "run failed"),
            _ => panic!("unexpected worker"),
        }
    }
}

#[tokio::test]
async fn shutdown_requests_stop_and_waits_for_cleanup() {
    let mut supervisor = Supervisor::new();
    let (ready, waiting) = oneshot::channel();
    let (cleaned, done) = oneshot::channel();
    supervisor
        .spawn(
            "worker",
            FailurePolicy::StopService,
            |mut stop| async move {
                ready.send(()).unwrap();
                stop.requested().await;
                assert!(stop.is_requested());
                cleaned.send(()).unwrap();
                Ok(())
            },
        )
        .unwrap();
    waiting.await.unwrap();
    let events = supervisor.shutdown(Duration::from_secs(2)).await;
    done.await.unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].name, "worker");
    assert!(matches!(events[0].outcome, TaskOutcome::Completed));
}

#[tokio::test]
async fn shutdown_aborts_and_joins_uncooperative_tasks() {
    let mut supervisor = Supervisor::new();
    let (started, waiting) = oneshot::channel();
    let (dropped, observed) = oneshot::channel();
    struct NotifyDrop(Option<oneshot::Sender<()>>);
    impl Drop for NotifyDrop {
        fn drop(&mut self) {
            if let Some(sender) = self.0.take() {
                let _ = sender.send(());
            }
        }
    }
    supervisor
        .spawn("stuck", FailurePolicy::StopService, |_| async move {
            let _guard = NotifyDrop(Some(dropped));
            started.send(()).unwrap();
            pending::<()>().await;
            Ok(())
        })
        .unwrap();
    waiting.await.unwrap();
    let events = supervisor.shutdown(Duration::from_millis(20)).await;
    observed.await.unwrap();
    assert_eq!(events.len(), 1);
    assert!(matches!(events[0].outcome, TaskOutcome::Aborted));
}

#[tokio::test]
async fn shutdown_reports_failures_and_rejects_duplicate_names() {
    let mut supervisor = Supervisor::new();
    let (ready, waiting) = oneshot::channel();
    supervisor
        .spawn(
            "worker",
            FailurePolicy::StopService,
            |mut stop| async move {
                ready.send(()).unwrap();
                stop.requested().await;
                anyhow::bail!("cleanup failed")
            },
        )
        .unwrap();
    assert!(supervisor
        .spawn("worker", FailurePolicy::StopService, |_| async { Ok(()) })
        .is_err());
    assert!(supervisor
        .spawn(" ", FailurePolicy::StopService, |_| async { Ok(()) })
        .is_err());
    waiting.await.unwrap();
    let events = supervisor.shutdown(Duration::from_secs(1)).await;
    assert!(
        matches!(&events[0].outcome, TaskOutcome::Failed(error) if error.to_string() == "cleanup failed")
    );
}

#[tokio::test]
async fn dropping_supervisor_cancels_worker_and_stop_signal() {
    let mut supervisor = Supervisor::new();
    let (ready, waiting) = oneshot::channel();
    let (signal, signal_wait) = oneshot::channel();
    supervisor
        .spawn("worker", FailurePolicy::StopService, |stop| async move {
            signal.send(stop).unwrap();
            ready.send(()).unwrap();
            pending::<()>().await;
            Ok(())
        })
        .unwrap();
    let mut stop = signal_wait.await.unwrap();
    waiting.await.unwrap();
    drop(supervisor);
    tokio::time::timeout(Duration::from_secs(1), stop.requested())
        .await
        .unwrap();
    assert!(stop.is_requested());
}
