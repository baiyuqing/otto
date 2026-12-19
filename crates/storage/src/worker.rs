//! Owned async I/O for adapters that must also provide synchronous compatibility ports.
//! Network futures run on a real runtime, never on a SQL driver thread.
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use tokio::sync::{mpsc, oneshot};

use super::{Error, Result};

pub(crate) type IoFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
type Job<T> = Box<dyn for<'a> FnOnce(&'a mut T) -> IoFuture<'a, ()> + Send>;

pub struct Worker<T: Send + 'static> {
    sender: Mutex<Option<mpsc::Sender<Job<T>>>>,
    thread: Arc<Mutex<Option<std::thread::JoinHandle<()>>>>,
}

impl<T: Send + 'static> Worker<T> {
    /// Capacity bounds submitted operations; initialization errors expose no SDK details.
    pub async fn open(
        capacity: usize,
        initialize: impl Future<Output = Result<T>> + Send + 'static,
    ) -> Result<Self> {
        if capacity == 0 {
            return Err(Error::Misuse("zero worker capacity".into()));
        }
        let (sender, mut receiver) = mpsc::channel::<Job<T>>(capacity);
        let (ready, opened) = oneshot::channel();
        let thread = std::thread::Builder::new()
            .name("otto-storage".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(_) => {
                        let _ = ready.send(Err(Error::Unavailable));
                        return;
                    }
                };
                runtime.block_on(async move {
                    let mut state = match initialize.await {
                        Ok(state) => state,
                        Err(error) => {
                            let _ = ready.send(Err(error));
                            return;
                        }
                    };
                    if ready.send(Ok(())).is_err() {
                        return;
                    }
                    // ponytail: one serial worker per adapter; a connection pool can
                    // use multiple workers when independent-operation throughput matters.
                    while let Some(job) = receiver.recv().await {
                        job(&mut state).await;
                    }
                });
            })
            .map_err(|_| Error::Unavailable)?;
        let worker = Self {
            sender: Mutex::new(Some(sender)),
            thread: Arc::new(Mutex::new(Some(thread))),
        };
        opened.await.map_err(|_| Error::Unavailable)??;
        Ok(worker)
    }

    fn submit<R: Send + 'static>(
        &self,
        operation: impl for<'a> FnOnce(&'a mut T) -> IoFuture<'a, R> + Send + 'static,
    ) -> Result<oneshot::Receiver<R>> {
        let (response, receiver) = oneshot::channel();
        let job: Job<T> = Box::new(move |state| {
            Box::pin(async move {
                let result = operation(state).await;
                // A canceled waiter does not cancel an accepted commit.
                let _ = response.send(result);
            })
        });
        self.sender
            .lock()
            .map_err(|_| Error::Unavailable)?
            .as_ref()
            .ok_or(Error::Closed)?
            .try_send(job)
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => Error::Busy("storage worker capacity".into()),
                mpsc::error::TrySendError::Closed(_) => Error::Closed,
            })?;
        Ok(receiver)
    }

    pub async fn call<R: Send + 'static>(
        &self,
        operation: impl for<'a> FnOnce(&'a mut T) -> IoFuture<'a, R> + Send + 'static,
    ) -> Result<R> {
        self.submit(operation)?
            .await
            .map_err(|_| Error::CommitUnknown)
    }

    /// Compatibility calls yield the multi-thread executor while the owned I/O
    /// runtime works. Single-thread callers must use `call().await`.
    pub fn call_blocking<R: Send + 'static>(
        &self,
        operation: impl for<'a> FnOnce(&'a mut T) -> IoFuture<'a, R> + Send + 'static,
    ) -> Result<R> {
        if tokio::runtime::Handle::try_current().is_ok_and(|handle| {
            handle.runtime_flavor() != tokio::runtime::RuntimeFlavor::MultiThread
        }) {
            return Err(Error::Misuse(
                "synchronous storage requires a blocking thread or multi-thread executor".into(),
            ));
        }
        let receiver = self.submit(operation)?;
        blocking(move || receiver.blocking_recv().map_err(|_| Error::CommitUnknown))
    }

    /// Reject new work before draining every accepted job, even if this waiter drops.
    pub async fn close(&self) -> Result<()> {
        self.sender.lock().map_err(|_| Error::Unavailable)?.take();
        let thread = self.thread.clone();
        tokio::task::spawn_blocking(move || drain(&thread))
            .await
            .map_err(|_| Error::CommitUnknown)?
    }

    #[cfg(test)]
    pub(crate) fn close_blocking(&self) -> Result<()> {
        self.sender.lock().map_err(|_| Error::Unavailable)?.take();
        blocking(|| drain(&self.thread))
    }
}

fn blocking<R>(operation: impl FnOnce() -> Result<R>) -> Result<R> {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(operation)
        }
        Ok(_) => Err(Error::Misuse(
            "synchronous storage requires a blocking thread or multi-thread executor".into(),
        )),
        Err(_) => operation(),
    }
}

fn drain(thread: &Mutex<Option<std::thread::JoinHandle<()>>>) -> Result<()> {
    let mut guard = thread.lock().map_err(|_| Error::CommitUnknown)?;
    if let Some(thread) = guard.take() {
        thread.join().map_err(|_| Error::CommitUnknown)?;
    }
    Ok(())
}

impl<T: Send + 'static> Drop for Worker<T> {
    fn drop(&mut self) {
        if let Ok(mut sender) = self.sender.lock() {
            sender.take();
        }
        let _ = match tokio::runtime::Handle::try_current() {
            Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
                tokio::task::block_in_place(|| drain(&self.thread))
            }
            _ => drain(&self.thread),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn synchronous_compatibility_yields_executor_to_async_network_runtime() {
        let worker = Worker::open(4, async { Ok(0usize) }).await.unwrap();
        let (release, waiting) = oneshot::channel();
        tokio::spawn(async move {
            tokio::task::yield_now().await;
            let _ = release.send(());
        });
        assert_eq!(
            worker
                .call_blocking(move |state| Box::pin(async move {
                    waiting.await.unwrap();
                    *state += 1;
                    *state
                }))
                .unwrap(),
            1
        );
        worker.close_blocking().unwrap();
    }

    #[tokio::test]
    async fn canceled_response_commits_once_and_close_drains_owned_work() {
        let committed = Arc::new(AtomicUsize::new(0));
        let state = committed.clone();
        let worker = Arc::new(Worker::open(4, async move { Ok(state) }).await.unwrap());
        let (accepted, submitted) = oneshot::channel();
        let (release, commit) = oneshot::channel();
        let owner = worker.clone();
        let waiter = tokio::spawn(async move {
            owner
                .call(move |state| {
                    Box::pin(async move {
                        let _ = accepted.send(());
                        let _ = commit.await;
                        state.fetch_add(1, Ordering::SeqCst);
                    })
                })
                .await
        });
        submitted.await.unwrap();
        waiter.abort();
        let closer = worker.clone();
        let closing = tokio::spawn(async move { closer.close().await });
        tokio::task::yield_now().await;
        assert!(!closing.is_finished());
        release.send(()).unwrap();
        closing.await.unwrap().unwrap();
        assert_eq!(committed.load(Ordering::SeqCst), 1);
        assert!(matches!(
            worker.call(|_| Box::pin(async {})).await,
            Err(Error::Closed)
        ));
    }

    const MISUSE: &str = "synchronous storage requires a blocking thread or multi-thread executor";
    // How long an accepted job keeps running after it signals that it started.
    // Close and drop must wait for it; without the wait the counter stays 0.
    const JOB_DURATION: std::time::Duration = std::time::Duration::from_millis(200);

    /// Submits a job that signals its start, blocks for `JOB_DURATION` and then
    /// increments the counter. Returns after the job has started.
    fn submit_slow_increment(worker: &Worker<Arc<AtomicUsize>>) -> oneshot::Receiver<usize> {
        let (started, wait_started) = std::sync::mpsc::channel();
        let receiver = worker
            .submit(move |state| {
                Box::pin(async move {
                    started.send(()).unwrap();
                    std::thread::sleep(JOB_DURATION);
                    state.fetch_add(1, Ordering::SeqCst) + 1
                })
            })
            .unwrap();
        wait_started
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        receiver
    }

    #[tokio::test]
    async fn close_returns_only_after_the_accepted_job_finished() {
        let committed = Arc::new(AtomicUsize::new(0));
        let state = committed.clone();
        let worker = Worker::open(4, async move { Ok(state) }).await.unwrap();
        let receiver = submit_slow_increment(&worker);
        worker.close().await.unwrap();
        assert_eq!(committed.load(Ordering::SeqCst), 1);
        assert_eq!(receiver.await.unwrap(), 1);
    }

    #[tokio::test]
    async fn close_reports_commit_unknown_when_a_job_panicked() {
        let worker = Worker::open(4, async { Ok(0usize) }).await.unwrap();
        let result = worker
            .call(|_| Box::pin(async { panic!("synthetic job failure") }))
            .await;
        assert!(matches!(result, Err(Error::CommitUnknown)), "{result:?}");
        assert!(matches!(worker.close().await, Err(Error::CommitUnknown)));
    }

    #[tokio::test]
    async fn blocking_close_on_a_current_thread_runtime_is_misuse() {
        let worker = Worker::open(4, async { Ok(0usize) }).await.unwrap();
        let error = worker.close_blocking().unwrap_err();
        assert!(
            matches!(&error, Error::Misuse(message) if message == MISUSE),
            "{error:?}"
        );
        assert!(matches!(
            worker.call(|_| Box::pin(async {})).await,
            Err(Error::Closed)
        ));
    }

    #[test]
    fn drop_outside_a_runtime_waits_for_the_accepted_job() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let committed = Arc::new(AtomicUsize::new(0));
        let state = committed.clone();
        let worker = runtime
            .block_on(Worker::open(4, async move { Ok(state) }))
            .unwrap();
        let receiver = submit_slow_increment(&worker);
        drop(worker);
        assert_eq!(committed.load(Ordering::SeqCst), 1);
        assert_eq!(receiver.blocking_recv().unwrap(), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn drop_on_the_only_executor_thread_lets_other_tasks_run() {
        // The job finishes only after a task on this runtime sends `release`.
        // Drop runs on the single executor thread, so that task can run during
        // the drop only if the drop hands the executor to another thread.
        let released = Arc::new(AtomicUsize::new(0));
        let state = released.clone();
        let worker = Worker::open(4, async move { Ok(state) }).await.unwrap();
        let (release, waiting) = std::sync::mpsc::channel::<()>();
        let _receiver = worker
            .submit(move |state| {
                Box::pin(async move {
                    // The wait blocks only the worker's own thread.
                    let outcome = waiting.recv_timeout(std::time::Duration::from_secs(5));
                    // 1: released by the other task; 2: timed out.
                    let code = if outcome.is_ok() { 1 } else { 2 };
                    state.store(code, Ordering::SeqCst);
                })
            })
            .unwrap();
        tokio::spawn(async move {
            let releaser = tokio::spawn(async move {
                let _ = release.send(());
            });
            drop(worker);
            releaser.await.unwrap();
        })
        .await
        .unwrap();
        assert_eq!(released.load(Ordering::SeqCst), 1);
    }
}
