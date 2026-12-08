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
/// (typically from `glib::spawn_future_local`).
pub async fn run<F, T>(fut: F) -> T
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    let (tx, rx) = tokio::sync::oneshot::channel();
    RUNTIME.spawn(async move {
        let _ = tx.send(fut.await);
    });
    rx.await.expect("background task was cancelled")
}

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
