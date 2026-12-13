//! What every handler shares, built once at start-up.

use sokkel_accounts::axum::Authenticator;
use sokkel_accounts::postgres::{Accounts, Caller};
use sokkel_problems::Problem;
use sokkel_telemetry::http::HttpMetrics;
use sqlx::PgPool;

use crate::access::Access;
use crate::http::live::Live;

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
            db,
        }
    }
}

/// A session's token to who is asking, for the `SignedIn` extractor: none
/// for a token that is unknown or has ended.
impl Authenticator for AppState {
    type Account = Caller<Access>;

    async fn authenticate(&self, token: &str) -> Result<Option<Caller<Access>>, Problem> {
        Ok(self.accounts.authenticate(token).await?)
    }
}
