//! Experimental service-task supervision primitives used by background jobs.

use anyhow::{bail, Result};
use futures::FutureExt;
use std::{
    collections::HashMap,
    future::{pending, Future},
    panic::AssertUnwindSafe,
    time::Duration,
};
use tokio::{
    sync::watch,
    task::{Id, JoinSet},
};

/// The application must decide how to act on a failed task.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum FailurePolicy {
    #[default]
    StopService,
    ReportAndContinue,
}

#[derive(Debug)]
pub enum TaskOutcome {
    Completed,
    Failed(anyhow::Error),
    Panicked,
    Aborted,
}

#[derive(Debug)]
pub struct TaskEvent {
    pub name: String,
    pub policy: FailurePolicy,
    pub outcome: TaskOutcome,
}

/// Cooperative stop signal. Closing the supervisor also requests shutdown.
#[derive(Clone, Debug)]
pub struct Shutdown(watch::Receiver<bool>);

impl Shutdown {
    pub fn is_requested(&self) -> bool {
        *self.0.borrow() || self.0.has_changed().is_err()
    }

    pub async fn requested(&mut self) {
        while !self.is_requested() {
            if self.0.changed().await.is_err() {
                break;
            }
        }
    }
}

/// Run a non-overlapping worker immediately and then after each fixed delay.
/// A worker error is returned without retry; shutdown waits for the current
/// invocation to finish. The worker may also observe the supplied stop signal.
pub async fn run_interval<F, Fut>(mut stop: Shutdown, delay: Duration, mut run: F) -> Result<()>
where
    F: FnMut(Shutdown) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    if delay.is_zero() {
        bail!("Service task interval must be greater than zero");
    }
    loop {
        if stop.is_requested() {
            return Ok(());
        }
        run(stop.clone()).await?;
        tokio::select! {
            biased;
            _ = stop.requested() => return Ok(()),
            _ = tokio::time::sleep(delay) => {}
        }
    }
}

/// Owns spawned tasks; callers must process every event and apply its policy.
pub struct Supervisor {
    stop: watch::Sender<bool>,
    tasks: JoinSet<TaskOutcome>,
    running: HashMap<Id, (String, FailurePolicy)>,
}

impl Default for Supervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl Supervisor {
    pub fn new() -> Self {
        let (stop, _) = watch::channel(false);
        Self {
            stop,
            tasks: JoinSet::new(),
            running: HashMap::new(),
        }
    }

    /// Register a named worker with its own cancellation receiver.
    ///
    /// The caller must report failure events, including `ReportAndContinue`
    /// events. The supervisor never retries or restarts a worker.
    pub fn spawn<F, Fut>(&mut self, name: &str, policy: FailurePolicy, make: F) -> Result<()>
    where
        F: FnOnce(Shutdown) -> Fut + Send + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        if name.trim().is_empty() {
            bail!("Service task name must not be empty");
        }
        if self.running.values().any(|(running, _)| running == name) {
            bail!("Service task `{name}` is already running");
        }
        let signal = Shutdown(self.stop.subscribe());
        // Create the future inside the task so a panicking factory is observed.
        let task = async move {
            match AssertUnwindSafe(async move { make(signal).await })
                .catch_unwind()
                .await
            {
                Ok(Ok(())) => TaskOutcome::Completed,
                Ok(Err(error)) => TaskOutcome::Failed(error),
                Err(_) => TaskOutcome::Panicked,
            }
        };
        let handle = self.tasks.spawn(task);
        self.running.insert(handle.id(), (name.to_owned(), policy));
        Ok(())
    }

    /// Wait for a task event. With no tasks, this waits until cancelled.
    pub async fn next_event(&mut self) -> TaskEvent {
        let result = match self.tasks.join_next_with_id().await {
            Some(result) => result,
            None => pending().await,
        };
        self.event(result)
    }

    fn event(
        &mut self,
        result: std::result::Result<(Id, TaskOutcome), tokio::task::JoinError>,
    ) -> TaskEvent {
        let (id, outcome) = match result {
            Ok((id, outcome)) => (id, outcome),
            Err(error) if error.is_cancelled() => (error.id(), TaskOutcome::Aborted),
            Err(error) => (error.id(), TaskOutcome::Panicked),
        };
        let (name, policy) = self.running.remove(&id).expect("registered task");
        TaskEvent {
            name,
            policy,
            outcome,
        }
    }

    /// Request cooperative stop, then abort and join tasks after the deadline.
    /// All task outcomes must be handled by the caller, including failures
    /// observed while shutting down and forced aborts.
    /// Like Tokio cancellation generally, aborts require tasks to yield; a
    /// blocking or non-yielding task can prevent shutdown from completing.
    pub async fn shutdown(mut self, grace: Duration) -> Vec<TaskEvent> {
        self.stop.send_replace(true);
        let mut events = Vec::new();
        let drain = async {
            while let Some(result) = self.tasks.join_next_with_id().await {
                events.push(self.event(result));
            }
        };
        if tokio::time::timeout(grace, drain).await.is_err() {
            self.tasks.abort_all();
            while let Some(result) = self.tasks.join_next_with_id().await {
                events.push(self.event(result));
            }
        }
        events
    }
}
