//! Background work linked to the request that started it.

use tracing::Span;

/// Link `span` to the span running now, and give it back.
///
/// Work a request starts but does not wait for (a fetch that takes
/// minutes, a search that outlives the request) should not be a child of
/// the request's span: the request's trace would stay open as long as the
/// work runs. Give the work a span of its own with `parent: None`, so it
/// starts a trace of its own, and link it to the request's with this: a
/// backend shows the link both ways, and the request's trace ends when the
/// request does.
///
/// ```
/// use tracing::info_span;
///
/// let request = info_span!("request");
/// let _in_request = request.enter();
///
/// let work = sokkel_telemetry::link_to_current(info_span!(parent: None, "report.build"));
/// // `work` starts a trace of its own, linked to the request's.
/// # drop(work);
/// ```
pub fn link_to_current(span: Span) -> Span {
    span.follows_from(Span::current());
    span
}

/// Run `future` on the Tokio runtime in `span`, linked to the span running
/// now: [`link_to_current`] and `tokio::spawn` in one.
///
/// Make `span` with `parent: None`, so the work starts a trace of its own.
///
/// ```
/// use tracing::info_span;
///
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() {
/// let request = info_span!("request");
/// let task = request.in_scope(|| {
///     sokkel_telemetry::spawn_linked(
///         info_span!(parent: None, "report.build", report.pages = 3),
///         async { 3 * 2 },
///     )
/// });
/// assert_eq!(task.await.unwrap(), 6);
/// # }
/// ```
#[cfg(feature = "tokio")]
pub fn spawn_linked<F>(span: Span, future: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    use tracing::Instrument as _;
    tokio::spawn(future.instrument(link_to_current(span)))
}
