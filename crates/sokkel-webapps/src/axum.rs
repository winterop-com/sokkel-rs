//! [`WebApps`] as a tower service, and an axum `Router` of it (the
//! `axum` feature).

use std::convert::Infallible;
use std::future::{Ready, ready};
use std::task::{Context, Poll};

use axum::Router;
use axum::response::Response;

use crate::serve::WebApps;

impl<B> tower::Service<http::Request<B>> for WebApps {
    type Response = Response;
    type Error = Infallible;
    type Future = Ready<Result<Response, Infallible>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: http::Request<B>) -> Self::Future {
        ready(Ok(self.answer(&request).map(axum::body::Body::from)))
    }
}

impl WebApps {
    /// A `Router` that answers every request with these apps. Merge it
    /// into one that has no fallback of its own, or give the apps to
    /// `Router::fallback_service` directly.
    ///
    /// ```
    /// use axum::{Router, routing::get};
    /// use sokkel_webapps::{MemoryFiles, WebApp, WebApps};
    ///
    /// let apps = WebApps::new().at("/", WebApp::new(MemoryFiles::new().with("index.html", "<p>app</p>")));
    /// let api: Router = Router::new().route("/api/health", get(|| async { "ok" }));
    ///
    /// let app: Router = api.clone().merge(apps.clone().router());
    /// // The same, with the apps as the fallback:
    /// let same: Router = api.fallback_service(apps);
    /// # drop((app, same));
    /// ```
    pub fn router<S: Clone + Send + Sync + 'static>(self) -> Router<S> {
        Router::new().fallback_service(self)
    }
}
