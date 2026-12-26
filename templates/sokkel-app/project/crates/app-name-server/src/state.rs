//! What every handler shares, built once at start-up.

use std::time::Duration;

use sokkel_accounts::axum::{Authenticator, CrossSiteGuard, SameSite, Secure, SessionCookie};
use sokkel_accounts::postgres::{Accounts, Caller};
use sokkel_problems::Problem;
use sokkel_telemetry::http::HttpMetrics;
use sqlx::PgPool;

use crate::access::Access;
use crate::config;
use crate::http::live::{Live, RECHECK_FEEDS};

/// The header a web app names itself in, picking its session cookie.
pub const CLIENT_HEADER: &str = "x-client";

/// What every handler shares. Cloning it is cheap: each part is shared.
#[derive(Clone)]
pub struct AppState {
    /// The database.
    pub db: PgPool,
    /// Accounts, their sessions and roles (`sokkel-accounts`).
    pub accounts: Accounts<Access>,
    /// The instruments the HTTP layer records with.
    pub http: HttpMetrics,
    /// The live feed's hub: a change published to an account's id
    /// reaches its open feeds (`sokkel-live`).
    pub live: Live,
    /// How often an open feed's session is looked up again; tests ask
    /// sooner.
    pub recheck_feeds: Duration,
    /// The cookie a web app's session is kept in: one per app, named by
    /// its `X-Client` header (`app_name_session_app`), `HttpOnly`,
    /// `SameSite=Strict` and sent to `/api` only.
    pub cookie: SessionCookie,
    /// What guards every route against requests another site causes: see
    /// `docs/architecture.md`.
    pub guard: CrossSiteGuard,
    /// Whether the API reference is served at `/api/docs`
    /// (`server.api_reference`): off unless the settings turn it on.
    pub api_reference: bool,
}

impl AppState {
    /// The state over `db`, recording with the global meter provider,
    /// which telemetry sets up.
    pub fn new(db: PgPool) -> AppState {
        AppState::with_meter(
            db,
            &opentelemetry::global::meter(crate::telemetry::SERVICE_NAME),
        )
    }

    /// The state over `db`, recording with `meter`: what tests use to read
    /// what was recorded.
    pub fn with_meter(db: PgPool, meter: &opentelemetry::metrics::Meter) -> AppState {
        AppState {
            accounts: Accounts::new(db.clone()),
            http: HttpMetrics::new(meter),
            live: Live::default(),
            recheck_feeds: RECHECK_FEEDS,
            cookie: session_cookie(),
            guard: CrossSiteGuard::new(),
            api_reference: false,
            db,
        }
    }

    /// The state with the server's settings for the session cookie, the
    /// hosts it answers and the API reference.
    pub fn with_server(mut self, server: &config::Server) -> AppState {
        if server.secure_cookies {
            self.cookie = self.cookie.secure(Secure::Always);
        }
        self.guard = CrossSiteGuard::new().allowed_hosts(&server.allowed_hosts);
        self.api_reference = server.api_reference;
        self
    }
}

/// The session cookie: one per web app, which names itself in `X-Client`,
/// and counts only on a request that does; `Secure` when the request came
/// over HTTPS, unless `server.secure_cookies` makes it always.
fn session_cookie() -> SessionCookie {
    SessionCookie::new("app_name_session")
        .client_header(axum::http::HeaderName::from_static(CLIENT_HEADER))
        .path("/api")
        .same_site(SameSite::Strict)
}

/// A session's token to who is asking, for the `SignedIn` extractor: none
/// for a token that is unknown or has ended. The token is the bearer token,
/// or else the web app's session cookie.
impl Authenticator for AppState {
    type Account = Caller<Access>;

    async fn authenticate(&self, token: &str) -> Result<Option<Caller<Access>>, Problem> {
        Ok(self.accounts.authenticate(token).await?)
    }

    /// A web app's session cookie, read when a request has no bearer
    /// token.
    fn session_cookie(&self) -> Option<&SessionCookie> {
        Some(&self.cookie)
    }
}
