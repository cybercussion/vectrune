//! Experimental dedicated-thread adapter for trusted native extensions.

use crate::native_extensions::{ExtensionResponse, NativeExtension};
use anyhow::{anyhow, Context, Result};
use serde_json::Value;
use std::path::PathBuf;
use tokio::sync::{mpsc, oneshot};

struct Request {
    value: Value,
    result: oneshot::Sender<Result<ExtensionResponse>>,
}

/// One thread-affine native instance, with a single-slot request queue.
///
/// Dropping the worker closes the queue but cannot interrupt a native call.
/// Call `shutdown` to observe destruction before allowing a service to restart.
pub struct NativeExtensionWorker {
    requests: Option<mpsc::Sender<Request>>,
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
                    if !request.result.is_closed() {
                        let _ = request.result.send(extension.invoke(&request.value));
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
                finished,
                cleanup_succeeded: None,
            },
            response,
        ))
    }

    /// An admitted call may continue after its future is cancelled; cancellation
    /// does not undo external effects. Calls already cancelled when dequeued are
    /// skipped, but cancellation can race with the start of a call.
    pub async fn invoke(&mut self, value: Value) -> Result<ExtensionResponse> {
        let requests = self
            .requests
            .as_ref()
            .ok_or_else(|| anyhow!("native extension worker is shutting down"))?;
        let (result, response) = oneshot::channel();
        requests
            .send(Request { value, result })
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
