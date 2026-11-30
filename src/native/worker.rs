//! Experimental dedicated-thread adapter for trusted native extensions.

use crate::native::abi::{ExtensionResponse, NativeExtension};
use anyhow::{anyhow, Context, Result};
use serde_json::Value;
use std::{path::PathBuf, sync::Arc};
use tokio::sync::{mpsc, oneshot, OwnedSemaphorePermit, Semaphore};

struct Request {
    value: Value,
    result: oneshot::Sender<Result<ExtensionResponse>>,
    permit: Option<OwnedSemaphorePermit>,
}

/// A bounded worker has no admission slots available; the call was not started.
#[derive(Debug)]
pub struct NativeWorkerBusy;

impl std::fmt::Display for NativeWorkerBusy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("native extension worker admission limit reached")
    }
}

impl std::error::Error for NativeWorkerBusy {}

/// One thread-affine native instance, with a single-slot request queue.
///
/// Dropping the worker closes the queue but cannot interrupt a native call.
/// Call `shutdown` to observe destruction before allowing a service to restart.
pub struct NativeExtensionWorker {
    requests: Option<mpsc::Sender<Request>>,
    admission: Option<Arc<Semaphore>>,
    finished: oneshot::Receiver<()>,
    cleanup_succeeded: Option<bool>,
}

impl NativeExtensionWorker {
    /// Load a trusted extension on its own OS thread.
    ///
    /// # Safety
    ///
    /// The caller must trust the library and all of its dynamic dependencies
    /// to follow the native ABI. Loading and calling them is unsandboxed.
    pub async unsafe fn start(path: PathBuf, config: Value) -> Result<(Self, ExtensionResponse)> {
        Self::start_inner(path, config, None).await
    }

    /// Load a trusted extension with a non-waiting limit on admitted calls.
    ///
    /// `max_admitted` counts active, queued, and queue-waiting calls. Excess
    /// calls return `NativeWorkerBusy` before invoking native code.
    ///
    /// # Safety
    ///
    /// The caller must trust the library and all of its dynamic dependencies
    /// to follow the native ABI. Loading and calling them is unsandboxed.
    pub async unsafe fn start_bounded(
        path: PathBuf,
        config: Value,
        max_admitted: usize,
    ) -> Result<(Self, ExtensionResponse)> {
        if max_admitted == 0 || max_admitted > Semaphore::MAX_PERMITS {
            return Err(anyhow!("invalid native worker admission limit"));
        }
        Self::start_inner(path, config, Some(Arc::new(Semaphore::new(max_admitted)))).await
    }

    async unsafe fn start_inner(
        path: PathBuf,
        config: Value,
        admission: Option<Arc<Semaphore>>,
    ) -> Result<(Self, ExtensionResponse)> {
        let (requests, mut receiver) = mpsc::channel::<Request>(1);
        let (ready, initialized) = oneshot::channel();
        let (done, finished) = oneshot::channel();
        std::thread::Builder::new()
            .name("vectrune-extension".into())
            .spawn(move || {
                let loaded = unsafe { NativeExtension::load(&path, &config) };
                let (mut extension, response) = match loaded {
                    Ok(value) => value,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                if ready.send(Ok(response)).is_err() {
                    return;
                }
                while let Some(request) = receiver.blocking_recv() {
                    let Request {
                        value,
                        result,
                        permit,
                    } = request;
                    if !result.is_closed() {
                        let response = extension.invoke(&value);
                        drop(permit);
                        let _ = result.send(response);
                    }
                }
                drop(extension);
                let _ = done.send(());
            })
            .context("cannot start native extension worker thread")?;
        let response = initialized
            .await
            .context("native extension worker stopped during initialization")??;
        Ok((
            Self {
                requests: Some(requests),
                admission,
                finished,
                cleanup_succeeded: None,
            },
            response,
        ))
    }

    /// An admitted call may continue after its future is cancelled; cancellation
    /// does not undo external effects. Calls already cancelled when dequeued are
    /// skipped, but cancellation can race with the start of a call.
    pub async fn invoke(&self, value: Value) -> Result<ExtensionResponse> {
        let requests = self
            .requests
            .as_ref()
            .ok_or_else(|| anyhow!("native extension worker is shutting down"))?;
        let permit = match &self.admission {
            Some(admission) => Some(
                Arc::clone(admission)
                    .try_acquire_owned()
                    .map_err(|_| NativeWorkerBusy)?,
            ),
            None => None,
        };
        let (result, response) = oneshot::channel();
        requests
            .send(Request {
                value,
                result,
                permit,
            })
            .await
            .map_err(|_| anyhow!("native extension worker stopped before accepting request"))?;
        response
            .await
            .context("native extension worker stopped during invocation")?
    }

    /// Close admission and wait for queued work and instance destruction.
    /// A blocked native call or destructor can make this wait indefinitely.
    /// This method can be called again if its future is cancelled.
    pub async fn shutdown(&mut self) -> Result<()> {
        self.requests.take();
        let succeeded = match self.cleanup_succeeded {
            Some(succeeded) => succeeded,
            None => {
                let succeeded = (&mut self.finished).await.is_ok();
                self.cleanup_succeeded = Some(succeeded);
                succeeded
            }
        };
        if !succeeded {
            return Err(anyhow!(
                "native extension worker stopped without completing cleanup"
            ));
        }
        Ok(())
    }
}
