//! An in-memory, single-worker queue. Nothing here is durable or Rune-exposed.
//!
//! Capacity counts waiting jobs, not the one executing. Completed records are
//! evicted oldest-first; queued and running records are never evicted. The host
//! must classify outcomes and should avoid sensitive data in acknowledged
//! results: the host must not return input or sensitive error details as a
//! result. Rust's process-wide panic hook can itself print callback panic
//! messages; this module neither installs a hook nor records panic payloads.
//!
//! `close` rejects new work. `drain_and_join` closes admission and waits for
//! every accepted callback; it has no timeout and does not cancel callbacks.
//! Dropping the runtime or process can lose work and status.

use futures::FutureExt;
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    io::{self, Write},
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex, MutexGuard, Weak},
};
use tokio::{sync::mpsc, task::JoinHandle};
use uuid::Uuid;

/// Limits apply to serialized JSON bytes. Both input and retained results are
/// bounded; allocations made inside the host callback are outside this bound.
#[derive(Clone, Copy, Debug)]
pub struct QueueConfig {
    pub capacity: usize,
    pub completed_retention: usize,
    pub max_input_bytes: usize,
    pub max_result_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartError {
    InvalidCapacity,
    InvalidCompletedRetention,
    InvalidInputLimit,
    InvalidResultLimit,
    NoRuntime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnqueueError {
    Closed,
    Full,
    InputTooLarge,
}

/// The host maps its protocol's outcomes to these categories. Only use
/// `Failed` when the host can establish that delivery failed or was not
/// attempted; use `DeliveryUnknown` when delivery might have occurred,
/// including malformed acknowledgements or transport/worker errors after
/// invocation. Never interpret an unknown response as a confirmed failure.
#[derive(Debug)]
pub enum ExecutionOutcome {
    /// Delivery was confirmed, with a safe-to-retain JSON result.
    Acknowledged(Value),
    /// Delivery is known to have failed or not to have been attempted.
    Failed,
    /// The host cannot determine whether delivery occurred.
    DeliveryUnknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureReason {
    HostReported,
    WorkerStoppedBeforeExecution,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnknownReason {
    HostReported,
    CallbackError,
    CallbackPanicked,
    WorkerStopped,
}

#[derive(Clone, Debug, PartialEq)]
pub enum JobStatus {
    Queued,
    Running,
    Acknowledged {
        result: Value,
    },
    /// Delivery was acknowledged, but the result exceeded the retention limit.
    AcknowledgedResultOmitted,
    Failed {
        reason: FailureReason,
    },
    DeliveryUnknown {
        reason: UnknownReason,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnknownJob;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinError {
    WorkerStopped,
}

struct Job {
    id: Uuid,
    input: Value,
}

struct Records {
    statuses: HashMap<Uuid, JobStatus>,
    completed: VecDeque<Uuid>,
    retention: usize,
}

impl Records {
    fn finish(&mut self, id: Uuid, status: JobStatus) {
        self.statuses.insert(id, status);
        self.completed.push_back(id);
        if self.completed.len() > self.retention {
            if let Some(oldest) = self.completed.pop_front() {
                self.statuses.remove(&oldest);
            }
        }
    }

    fn worker_stopped(&mut self) {
        let unfinished: Vec<_> = self
            .statuses
            .iter()
            .filter_map(|(&id, status)| match status {
                JobStatus::Queued => Some((
                    id,
                    JobStatus::Failed {
                        reason: FailureReason::WorkerStoppedBeforeExecution,
                    },
                )),
                JobStatus::Running => Some((
                    id,
                    JobStatus::DeliveryUnknown {
                        reason: UnknownReason::WorkerStopped,
                    },
                )),
                _ => None,
            })
            .collect();
        for (id, status) in unfinished {
            self.finish(id, status);
        }
    }
}

struct Admission {
    sender: Option<mpsc::Sender<Job>>,
}

/// Cloneable admission/status handle. Dropping all queue and worker handles
/// closes admission; keeping the worker permits an explicit drain and join.
#[derive(Clone)]
pub struct Queue {
    admission: Arc<Mutex<Admission>>,
    records: Arc<Mutex<Records>>,
    max_input_bytes: usize,
}

/// Owns the supervised task. Keep this to observe and join the worker.
#[must_use]
pub struct Worker {
    admission: Arc<Mutex<Admission>>,
    records: Arc<Mutex<Records>>,
    task: JoinHandle<bool>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// Count serialized bytes without allocating a second copy of the JSON.
fn fits(value: &Value, limit: usize) -> bool {
    struct Counter {
        remaining: usize,
    }
    impl Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() > self.remaining {
                return Err(io::Error::other("JSON size limit exceeded"));
            }
            self.remaining -= bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Counter { remaining: limit }, value).is_ok()
}

/// Start one serial worker on the current Tokio runtime.
///
/// An unclassified callback error or panic is recorded as delivery unknown,
/// because the callback may already have caused an external side effect. A
/// known-not-sent host error should instead be explicitly mapped to `Failed`.
pub fn start<F, Fut, E>(config: QueueConfig, mut execute: F) -> Result<(Queue, Worker), StartError>
where
    F: FnMut(Value) -> Fut + Send + 'static,
    Fut: Future<Output = Result<ExecutionOutcome, E>> + Send + 'static,
    E: Send + 'static,
{
    if config.capacity == 0 || config.capacity > tokio::sync::Semaphore::MAX_PERMITS {
        return Err(StartError::InvalidCapacity);
    }
    if config.completed_retention == 0 {
        return Err(StartError::InvalidCompletedRetention);
    }
    if config.max_input_bytes == 0 {
        return Err(StartError::InvalidInputLimit);
    }
    if config.max_result_bytes == 0 {
        return Err(StartError::InvalidResultLimit);
    }
    let runtime = tokio::runtime::Handle::try_current().map_err(|_| StartError::NoRuntime)?;
    let (sender, mut receiver) = mpsc::channel::<Job>(config.capacity);
    let admission = Arc::new(Mutex::new(Admission {
        sender: Some(sender),
    }));
    let records = Arc::new(Mutex::new(Records {
        statuses: HashMap::new(),
        completed: VecDeque::new(),
        retention: config.completed_retention,
    }));
    let worker_records = Arc::clone(&records);
    let weak_admission: Weak<Mutex<Admission>> = Arc::downgrade(&admission);
    let task = runtime.spawn(async move {
        let work = async {
            while let Some(job) = receiver.recv().await {
                lock(&worker_records)
                    .statuses
                    .insert(job.id, JobStatus::Running);
                // Include both callback creation and polling in the unwind boundary.
                let result = AssertUnwindSafe(async { execute(job.input).await })
                    .catch_unwind()
                    .await;
                let status = match result {
                    Ok(Ok(ExecutionOutcome::Acknowledged(result))) => {
                        if fits(&result, config.max_result_bytes) {
                            JobStatus::Acknowledged { result }
                        } else {
                            JobStatus::AcknowledgedResultOmitted
                        }
                    }
                    Ok(Ok(ExecutionOutcome::Failed)) => JobStatus::Failed {
                        reason: FailureReason::HostReported,
                    },
                    Ok(Ok(ExecutionOutcome::DeliveryUnknown)) => JobStatus::DeliveryUnknown {
                        reason: UnknownReason::HostReported,
                    },
                    Ok(Err(_)) => JobStatus::DeliveryUnknown {
                        reason: UnknownReason::CallbackError,
                    },
                    Err(_) => JobStatus::DeliveryUnknown {
                        reason: UnknownReason::CallbackPanicked,
                    },
                };
                lock(&worker_records).finish(job.id, status);
            }
        };
        let healthy = AssertUnwindSafe(work).catch_unwind().await.is_ok();
        if !healthy {
            if let Some(admission) = weak_admission.upgrade() {
                lock(&admission).sender.take();
            }
            lock(&worker_records).worker_stopped();
        }
        healthy
    });
    Ok((
        Queue {
            admission: Arc::clone(&admission),
            records: Arc::clone(&records),
            max_input_bytes: config.max_input_bytes,
        },
        Worker {
            admission,
            records,
            task,
        },
    ))
}

impl Queue {
    /// Immediate admission; on rejection no ID or status record is created.
    pub fn enqueue(&self, input: Value) -> Result<Uuid, EnqueueError> {
        if !fits(&input, self.max_input_bytes) {
            return Err(EnqueueError::InputTooLarge);
        }
        let admission = lock(&self.admission);
        let sender = admission.sender.as_ref().ok_or(EnqueueError::Closed)?;
        let permit = sender.try_reserve().map_err(|error| match error {
            mpsc::error::TrySendError::Full(_) => EnqueueError::Full,
            mpsc::error::TrySendError::Closed(_) => EnqueueError::Closed,
        })?;
        let mut records = lock(&self.records);
        let id = loop {
            let id = Uuid::new_v4();
            if !records.statuses.contains_key(&id) {
                break id;
            }
        };
        records.statuses.insert(id, JobStatus::Queued);
        permit.send(Job { id, input });
        Ok(id)
    }

    /// Unknown includes never-issued IDs and evicted completed records.
    pub fn status(&self, id: Uuid) -> Result<JobStatus, UnknownJob> {
        lock(&self.records)
            .statuses
            .get(&id)
            .cloned()
            .ok_or(UnknownJob)
    }

    /// Close admission without cancelling accepted jobs. Idempotent.
    pub fn close(&self) {
        lock(&self.admission).sender.take();
    }
}

impl Worker {
    /// Close admission and wait for accepted work, including the running job.
    pub async fn drain_and_join(self) -> Result<(), JoinError> {
        lock(&self.admission).sender.take();
        match self.task.await {
            Ok(true) => Ok(()),
            Ok(false) => Err(JoinError::WorkerStopped),
            Err(_) => {
                lock(&self.records).worker_stopped();
                Err(JoinError::WorkerStopped)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::{mpsc, Semaphore};

    fn config() -> QueueConfig {
        QueueConfig {
            capacity: 2,
            completed_retention: 8,
            max_input_bytes: 100,
            max_result_bytes: 100,
        }
    }

    #[test]
    fn validates_configuration_and_runtime() {
        fn start_with(c: QueueConfig) -> Result<(Queue, Worker), StartError> {
            start(c, |_| async { Ok::<_, ()>(ExecutionOutcome::Failed) })
        }
        let mut c = config();
        c.capacity = 0;
        assert!(matches!(start_with(c), Err(StartError::InvalidCapacity)));
        c.capacity = tokio::sync::Semaphore::MAX_PERMITS + 1;
        assert!(matches!(start_with(c), Err(StartError::InvalidCapacity)));
        c = config();
        c.completed_retention = 0;
        assert!(matches!(
            start_with(c),
            Err(StartError::InvalidCompletedRetention)
        ));
        c = config();
        c.max_input_bytes = 0;
        assert!(matches!(start_with(c), Err(StartError::InvalidInputLimit)));
        c = config();
        c.max_result_bytes = 0;
        assert!(matches!(start_with(c), Err(StartError::InvalidResultLimit)));
        assert!(matches!(start_with(config()), Err(StartError::NoRuntime)));
    }

    #[tokio::test]
    async fn saturation_order_status_and_drain() {
        let gate = Arc::new(Semaphore::new(0));
        let (entered_tx, mut entered_rx) = mpsc::unbounded_channel();
        let callback_gate = Arc::clone(&gate);
        let (queue, worker) = start(config(), move |input| {
            let gate = Arc::clone(&callback_gate);
            let entered = entered_tx.clone();
            async move {
                entered.send(input).unwrap();
                gate.acquire().await.unwrap().forget();
                Ok::<_, ()>(ExecutionOutcome::Acknowledged(json!("done")))
            }
        })
        .unwrap();
        let first = queue.enqueue(json!(1)).unwrap();
        assert_eq!(entered_rx.recv().await, Some(json!(1)));
        let second = queue.enqueue(json!(2)).unwrap();
        let third = queue.enqueue(json!(3)).unwrap();
        assert_eq!(queue.enqueue(json!(4)), Err(EnqueueError::Full));
        assert_eq!(queue.status(first), Ok(JobStatus::Running));
        assert_eq!(queue.status(second), Ok(JobStatus::Queued));
        assert_eq!(queue.status(third), Ok(JobStatus::Queued));
        assert_eq!(queue.status(Uuid::new_v4()), Err(UnknownJob));
        queue.close();
        queue.close();
        assert_eq!(queue.enqueue(json!(5)), Err(EnqueueError::Closed));
        gate.add_permits(1);
        assert_eq!(entered_rx.recv().await, Some(json!(2)));
        assert_eq!(
            queue.status(first),
            Ok(JobStatus::Acknowledged {
                result: json!("done")
            })
        );
        gate.add_permits(1);
        assert_eq!(entered_rx.recv().await, Some(json!(3)));
        gate.add_permits(1);
        assert_eq!(worker.drain_and_join().await, Ok(()));
        assert_eq!(
            queue.status(third),
            Ok(JobStatus::Acknowledged {
                result: json!("done")
            })
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_admission_is_atomic_and_bounded() {
        let gate = Arc::new(Semaphore::new(0));
        let (entered_tx, mut entered_rx) = mpsc::unbounded_channel();
        let callback_gate = Arc::clone(&gate);
        let (queue, worker) = start(config(), move |_| {
            let gate = Arc::clone(&callback_gate);
            let entered = entered_tx.clone();
            async move {
                entered.send(()).unwrap();
                gate.acquire().await.unwrap().forget();
                Ok::<_, ()>(ExecutionOutcome::Failed)
            }
        })
        .unwrap();
        let running = queue.enqueue(json!(0)).unwrap();
        entered_rx.recv().await.unwrap();
        let barrier = Arc::new(tokio::sync::Barrier::new(33));
        let mut tasks = Vec::new();
        for n in 0..32 {
            let queue = queue.clone();
            let barrier = Arc::clone(&barrier);
            tasks.push(tokio::spawn(async move {
                barrier.wait().await;
                let result = queue.enqueue(json!(n));
                if let Ok(id) = result {
                    assert_eq!(queue.status(id), Ok(JobStatus::Queued));
                }
                result
            }));
        }
        barrier.wait().await;
        let mut accepted = Vec::new();
        let mut rejected = 0;
        for task in tasks {
            match task.await.unwrap() {
                Ok(id) => accepted.push(id),
                Err(EnqueueError::Full) => rejected += 1,
                other => panic!("unexpected admission: {other:?}"),
            }
        }
        assert_eq!(accepted.len(), 2);
        assert_ne!(accepted[0], accepted[1]);
        assert_eq!(rejected, 30);
        assert_eq!(lock(&queue.records).statuses.len(), 3);
        assert_eq!(queue.status(running), Ok(JobStatus::Running));
        gate.add_permits(3);
        assert_eq!(worker.drain_and_join().await, Ok(()));
        for id in accepted {
            assert_eq!(
                queue.status(id),
                Ok(JobStatus::Failed {
                    reason: FailureReason::HostReported
                })
            );
        }
    }

    #[tokio::test]
    async fn outcomes_errors_panics_and_no_retries() {
        let calls = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&calls);
        let (queue, worker) = start(config(), move |input| {
            count.fetch_add(1, Ordering::SeqCst);
            async move {
                match input.as_u64().unwrap() {
                    0 => Ok(ExecutionOutcome::DeliveryUnknown),
                    1 => Ok(ExecutionOutcome::Failed),
                    2 => Err("unsafe error body"),
                    3 => panic!("unsafe panic body"),
                    _ => Ok(ExecutionOutcome::Acknowledged(json!("ok"))),
                }
            }
        })
        .unwrap();
        let mut ids = Vec::new();
        // Drain each item deterministically without relying on scheduling sleeps.
        for n in 0..5 {
            loop {
                match queue.enqueue(json!(n)) {
                    Ok(id) => {
                        ids.push(id);
                        break;
                    }
                    Err(EnqueueError::Full) => tokio::task::yield_now().await,
                    other => panic!("unexpected admission: {other:?}"),
                }
            }
        }
        worker.drain_and_join().await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 5);
        assert_eq!(
            queue.status(ids[0]),
            Ok(JobStatus::DeliveryUnknown {
                reason: UnknownReason::HostReported
            })
        );
        assert_eq!(
            queue.status(ids[1]),
            Ok(JobStatus::Failed {
                reason: FailureReason::HostReported
            })
        );
        assert_eq!(
            queue.status(ids[2]),
            Ok(JobStatus::DeliveryUnknown {
                reason: UnknownReason::CallbackError
            })
        );
        assert_eq!(
            queue.status(ids[3]),
            Ok(JobStatus::DeliveryUnknown {
                reason: UnknownReason::CallbackPanicked
            })
        );
        assert_eq!(
            queue.status(ids[4]),
            Ok(JobStatus::Acknowledged {
                result: json!("ok")
            })
        );
    }

    #[tokio::test]
    async fn panic_when_creating_future_is_also_uncertain() {
        let (queue, worker) = start(
            config(),
            |_| -> std::future::Ready<Result<ExecutionOutcome, ()>> {
                panic!("callback construction panic")
            },
        )
        .unwrap();
        let id = queue.enqueue(json!(1)).unwrap();
        worker.drain_and_join().await.unwrap();
        assert_eq!(
            queue.status(id),
            Ok(JobStatus::DeliveryUnknown {
                reason: UnknownReason::CallbackPanicked
            })
        );
    }

    #[tokio::test]
    async fn unexpected_worker_panic_closes_and_resolves_unfinished_jobs() {
        struct PanickingError;
        impl Drop for PanickingError {
            fn drop(&mut self) {
                panic!("unsafe destructor detail");
            }
        }
        let gate = Arc::new(Semaphore::new(0));
        let (entered_tx, mut entered_rx) = mpsc::unbounded_channel();
        let callback_gate = Arc::clone(&gate);
        let (queue, worker) = start(config(), move |_| {
            let gate = Arc::clone(&callback_gate);
            let entered = entered_tx.clone();
            async move {
                entered.send(()).unwrap();
                gate.acquire().await.unwrap().forget();
                Err::<ExecutionOutcome, _>(PanickingError)
            }
        })
        .unwrap();
        let running = queue.enqueue(json!(1)).unwrap();
        entered_rx.recv().await.unwrap();
        let queued = queue.enqueue(json!(2)).unwrap();
        gate.add_permits(1);
        assert_eq!(worker.drain_and_join().await, Err(JoinError::WorkerStopped));
        assert_eq!(
            queue.status(running),
            Ok(JobStatus::DeliveryUnknown {
                reason: UnknownReason::CallbackError
            })
        );
        assert_eq!(
            queue.status(queued),
            Ok(JobStatus::Failed {
                reason: FailureReason::WorkerStoppedBeforeExecution
            })
        );
        assert_eq!(queue.enqueue(json!(3)), Err(EnqueueError::Closed));
    }

    #[test]
    fn interrupted_running_is_uncertain_and_queued_is_not_delivered() {
        let running = Uuid::new_v4();
        let queued = Uuid::new_v4();
        let mut records = Records {
            statuses: HashMap::from([(running, JobStatus::Running), (queued, JobStatus::Queued)]),
            completed: VecDeque::new(),
            retention: 2,
        };
        records.worker_stopped();
        assert_eq!(
            records.statuses.get(&running),
            Some(&JobStatus::DeliveryUnknown {
                reason: UnknownReason::WorkerStopped
            })
        );
        assert_eq!(
            records.statuses.get(&queued),
            Some(&JobStatus::Failed {
                reason: FailureReason::WorkerStoppedBeforeExecution
            })
        );
    }

    #[tokio::test]
    async fn eviction_does_not_remove_running_or_queued_records() {
        let mut c = config();
        c.completed_retention = 1;
        let gate = Arc::new(Semaphore::new(0));
        let (entered_tx, mut entered_rx) = mpsc::unbounded_channel();
        let callback_gate = Arc::clone(&gate);
        let (queue, worker) = start(c, move |input| {
            let gate = Arc::clone(&callback_gate);
            let entered = entered_tx.clone();
            async move {
                entered.send(input).unwrap();
                gate.acquire().await.unwrap().forget();
                Ok::<_, ()>(ExecutionOutcome::Acknowledged(Value::Null))
            }
        })
        .unwrap();
        let first = queue.enqueue(json!(1)).unwrap();
        assert_eq!(entered_rx.recv().await, Some(json!(1)));
        let second = queue.enqueue(json!(2)).unwrap();
        let third = queue.enqueue(json!(3)).unwrap();
        gate.add_permits(1);
        assert_eq!(entered_rx.recv().await, Some(json!(2)));
        gate.add_permits(1);
        assert_eq!(entered_rx.recv().await, Some(json!(3)));
        assert_eq!(queue.status(first), Err(UnknownJob));
        assert_eq!(
            queue.status(second),
            Ok(JobStatus::Acknowledged {
                result: Value::Null
            })
        );
        assert_eq!(queue.status(third), Ok(JobStatus::Running));
        let fourth = queue.enqueue(json!(4)).unwrap();
        assert_eq!(queue.status(fourth), Ok(JobStatus::Queued));
        assert_eq!(lock(&queue.records).statuses.len(), 3);
        gate.add_permits(2);
        worker.drain_and_join().await.unwrap();
        assert_eq!(queue.status(third), Err(UnknownJob));
        assert_eq!(
            queue.status(fourth),
            Ok(JobStatus::Acknowledged {
                result: Value::Null
            })
        );
    }

    #[tokio::test]
    async fn evicts_oldest_completed_without_evicting_pending() {
        let mut c = config();
        c.completed_retention = 1;
        let (queue, worker) = start(c, |_| async move {
            Ok::<_, ()>(ExecutionOutcome::Acknowledged(Value::Null))
        })
        .unwrap();
        let first = queue.enqueue(json!(1)).unwrap();
        let second = queue.enqueue(json!(2)).unwrap();
        worker.drain_and_join().await.unwrap();
        assert_eq!(queue.status(first), Err(UnknownJob));
        assert_eq!(
            queue.status(second),
            Ok(JobStatus::Acknowledged {
                result: Value::Null
            })
        );
        assert_eq!(lock(&queue.records).statuses.len(), 1);
    }

    #[tokio::test]
    async fn enforces_serialized_input_and_result_limits() {
        let mut c = config();
        c.max_input_bytes = 3;
        c.max_result_bytes = 3;
        let (queue, worker) = start(c, |input| async move {
            let result = if input == json!(1) {
                json!("too big")
            } else {
                json!("x")
            };
            Ok::<_, ()>(ExecutionOutcome::Acknowledged(result))
        })
        .unwrap();
        assert_eq!(queue.enqueue(json!("xx")), Err(EnqueueError::InputTooLarge));
        assert!(lock(&queue.records).statuses.is_empty());
        let a = queue.enqueue(json!(1)).unwrap();
        let b = queue.enqueue(json!("x")).unwrap();
        worker.drain_and_join().await.unwrap();
        assert_eq!(queue.status(a), Ok(JobStatus::AcknowledgedResultOmitted));
        assert_eq!(
            queue.status(b),
            Ok(JobStatus::Acknowledged { result: json!("x") })
        );
    }

    #[tokio::test]
    async fn joining_closes_admission_and_waits_for_callback() {
        let gate = Arc::new(Semaphore::new(0));
        let (entered_tx, mut entered_rx) = mpsc::unbounded_channel();
        let callback_gate = Arc::clone(&gate);
        let (queue, worker) = start(config(), move |_| {
            let gate = Arc::clone(&callback_gate);
            let entered = entered_tx.clone();
            async move {
                entered.send(()).unwrap();
                gate.acquire().await.unwrap().forget();
                Ok::<_, ()>(ExecutionOutcome::Acknowledged(Value::Null))
            }
        })
        .unwrap();
        let id = queue.enqueue(json!(1)).unwrap();
        entered_rx.recv().await.unwrap();
        let join = tokio::spawn(worker.drain_and_join());
        // Wait until the join task has actually closed admission.
        while lock(&queue.admission).sender.is_some() {
            tokio::task::yield_now().await;
        }
        assert!(!join.is_finished());
        assert_eq!(queue.enqueue(json!(2)), Err(EnqueueError::Closed));
        assert_eq!(queue.status(id), Ok(JobStatus::Running));
        gate.add_permits(1);
        assert_eq!(join.await.unwrap(), Ok(()));
        assert_eq!(
            queue.status(id),
            Ok(JobStatus::Acknowledged {
                result: Value::Null
            })
        );
    }
}
