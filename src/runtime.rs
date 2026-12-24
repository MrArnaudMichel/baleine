//! Bridge between the GLib main loop (where every widget lives) and a Tokio
//! runtime (required by bollard). Futures run on Tokio worker threads, results
//! come back to the GTK thread through channels that GLib futures can await.

use std::future::Future;
use std::sync::LazyLock;

static RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .thread_name("baleine-tokio")
        .build()
        .expect("cannot start the Tokio runtime")
});

/// Run `fut` on the Tokio runtime and await its output from any executor
/// (typically from `glib::spawn_future_local`). A panic in `fut` becomes an
/// error instead of bringing the interface down with it.
pub async fn run<F, T>(fut: F) -> anyhow::Result<T>
where
    F: Future<Output = anyhow::Result<T>> + Send + 'static,
    T: Send + 'static,
{
    match RUNTIME.spawn(fut).await {
        Ok(result) => result,
        Err(e) if e.is_panic() => {
            let payload = e.into_panic();
            let msg = payload
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown error".into());
            Err(anyhow::anyhow!("internal error: {msg}"))
        }
        Err(_) => Err(anyhow::anyhow!("the background task was cancelled")),
    }
}

/// Like [`run`], but the task can be stopped with the returned handle; it
/// then resolves to a "cancelled" error.
pub fn abortable<F, T>(
    fut: F,
) -> (
    impl Future<Output = anyhow::Result<T>>,
    tokio::task::AbortHandle,
)
where
    F: Future<Output = anyhow::Result<T>> + Send + 'static,
    T: Send + 'static,
{
    let handle = RUNTIME.spawn(fut);
    let abort = handle.abort_handle();
    let fut = async move {
        match handle.await {
            Ok(result) => result,
            Err(e) if e.is_cancelled() => Err(anyhow::Error::new(Cancelled)),
            Err(_) => Err(anyhow::anyhow!("internal error in a background task")),
        }
    };
    (fut, abort)
}

/// The error of a task stopped by the user.
#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("cancelled")
    }
}

impl std::error::Error for Cancelled {}

/// Start a long-running producer on Tokio. It receives a sender and should stop
/// as soon as `send` fails, which happens when the GTK side drops the receiver.
pub fn channel<T, F, Fut>(capacity: usize, producer: F) -> async_channel::Receiver<T>
where
    T: Send + 'static,
    F: FnOnce(async_channel::Sender<T>) -> Fut,
    Fut: Future<Output = ()> + Send + 'static,
{
    let (tx, rx) = async_channel::bounded(capacity.max(1));
    RUNTIME.spawn(producer(tx));
    rx
}
