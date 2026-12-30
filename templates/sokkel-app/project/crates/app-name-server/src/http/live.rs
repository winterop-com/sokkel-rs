//! The live feed: one WebSocket per open app, served by `sokkel-live`, so
//! the app hears of a change without polling. The app sends its token
//! first, or, a web app whose session is in its cookie, an `auth` without
//! one (the handshake carries the cookie, taken only from a page on this
//! host); the server answers `ready`, then each change to the account's
//! notes as it happens, from any device. A dropped connection reconnects
//! and is `ready` again; the app fetches what is current then, so nothing
//! is replayed. While a feed is open its session is looked up again every
//! [`RECHECK_FEEDS`], so a feed does not outlive a sign-out.
//!
//! The crate drives the socket and fans each message out to the account's
//! open feeds (one topic per account, published by the handler that made
//! the change); `Readers` is this server's side: who may connect, which
//! topics they read, and how a message is written. The messages are
//! [`ServerMessage`] and [`ClientMessage`], written as they are (a `type`
//! field), which is what `@winterop-com/sokkel-api`'s `connectLive` reads.

use std::time::Duration;

use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use utoipa::IntoParams;
use sokkel_accounts::postgres::Caller;
use sokkel_live::socket::{Close, Feed, Refusal, Socket};
use sokkel_live::{Hub, Outgoing};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use super::error::{ApiError, Problem};
use super::notes::Note;
use crate::access::Access;
use crate::state::AppState;

/// How long an app has to send its token after opening the socket.
const HELLO_WITHIN: Duration = Duration::from_secs(10);

/// How often an open feed's session is looked up again: about how long a
/// feed may outlive a sign-out. A look does not count as using the
/// session, so an open feed keeps no idle session alive.
pub const RECHECK_FEEDS: Duration = Duration::from_secs(30);

/// The hub every change is published to: one topic per account, its id.
pub type Live = Hub<Uuid, ServerMessage>;

/// What the server sends on the live feed.
#[derive(Clone, Debug, Serialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    /// The token was taken: changes follow from here. Sent again after
    /// each reconnect, when the app should fetch what is current.
    Ready {
        /// The signed-in account.
        account_id: Uuid,
    },
    /// A note of yours was written, here or on another device.
    Note {
        /// The note.
        note: Note,
    },
    /// The token was refused, or its session has ended since
    /// (`unauthorized`); the socket closes.
    Error {
        /// What went wrong: `unauthorized`.
        code: String,
        /// The same, in words for people.
        message: String,
    },
}

/// What an app sends on the live feed.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    /// The first message: the session's token, or none for a web app
    /// whose session is in its cookie.
    Auth {
        /// The bearer token from signing up or in.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token: Option<String>,
    },
}

/// Who opens the feed.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Opener {
    /// The web app opening it, such as `app`, as in its `X-Client` header: the
    /// handshake's cookie for that app stands for the session when the
    /// `auth` message has no token. A browser sets no header of a page's
    /// choosing on a WebSocket, so the app is named here.
    pub client: Option<String>,
}

/// The live route.
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(live))
}

/// Open the live feed
///
/// A WebSocket that brings changes as they happen, so the app need not
/// poll. Send an `auth` message with the session's token within ten
/// seconds, or, from a web app opened with `client`, an `auth` with none,
/// its cookie standing for the session; the server answers `ready`, then a
/// `note` message for each note of yours written from then on. A wrong or
/// missing token gets an `error` with the code `unauthorized`, and the
/// socket closes (1008); so does a feed whose session ends while it is
/// open, within half a minute. If the server cannot look the session up,
/// the socket closes with 1013 and no `error`: connect again later. The
/// messages are the `ClientMessage` and
/// `ServerMessage` schemas. A handshake whose `Origin` is not this host is
/// refused.
///
/// **Who:** a signed-in account, with the token in the first message or
/// the web app's cookie.
#[utoipa::path(get, path = "/live", tag = "live", params(Opener),
    responses(
        (status = SWITCHING_PROTOCOLS, description = "The live feed, as a WebSocket"),
        (status = BAD_REQUEST, body = Problem, description = "The request is not a WebSocket upgrade (`bad_request`)"),
        (status = FORBIDDEN, body = Problem, description = "The handshake comes from a page on another host (`cross_site`)"),
    ))]
async fn live(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(opener): Query<Opener>,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    // The app's cookie, only from a page on this host: a page elsewhere,
    // even under the same domain, cannot open its feed.
    let cookie = state
        .cookie
        .handshake_token(&headers, opener.client.as_deref())
        .map(str::to_owned);
    match ws {
        Ok(ws) => {
            let every = state.recheck_feeds;
            Socket::new(state.live.clone(), Readers { state, cookie })
                .hello_within(HELLO_WITHIN)
                .recheck_every(Some(every))
                .upgrade(ws)
        }
        Err(rejection) => ApiError::from(Problem::bad_request("bad_request", rejection.body_text()))
            .into_response(),
    }
}

/// This server's side of the live feed: the state, and the session cookie
/// the feed was opened with, if any.
struct Readers {
    state: AppState,
    cookie: Option<String>,
}

/// Who a feed is open for, and the token it was opened with, to look its
/// session up again.
struct Reader {
    caller: Caller<Access>,
    token: String,
}

/// The refusal of a token that is wrong, missing or no longer a session's.
fn signed_out() -> Refusal<ServerMessage> {
    Refusal::new().with_message(ServerMessage::Error {
        code: "unauthorized".into(),
        message: "Sign in first.".into(),
    })
}

/// The refusal while the database does not answer: the token may be good.
/// It has no `unauthorized` message, which would stop the app for good.
/// 1013 is "try again later": the app opens the feed again after a pause.
fn unavailable() -> Refusal<ServerMessage> {
    Refusal::new().with_close(Close::new(1013, "unavailable"))
}

impl Feed for Readers {
    /// An account: each account's changes go to its open feeds.
    type Topic = Uuid;
    type Message = ServerMessage;
    type Caller = Reader;

    async fn authenticate(&self, hello: Option<&str>) -> Result<Reader, Refusal<ServerMessage>> {
        // A token in the message comes first; with none, the cookie.
        let token = match hello.map(serde_json::from_str::<ClientMessage>) {
            Some(Ok(ClientMessage::Auth { token: Some(token) })) => token,
            Some(Ok(ClientMessage::Auth { token: None })) => {
                self.cookie.clone().unwrap_or_default()
            }
            _ => String::new(),
        };
        match self.state.accounts.authenticate(&token).await {
            Ok(Some(caller)) => Ok(Reader { caller, token }),
            Ok(None) => Err(signed_out()),
            Err(_) => Err(unavailable()),
        }
    }

    /// Whether the session is still there: signed out here or on another
    /// device, the feed is refused and closes; roles that changed replace
    /// the caller's. A database that does not answer keeps the feed until
    /// the next look, so a short outage signs nobody out.
    async fn recheck(&self, reader: &Reader) -> Result<Option<Reader>, Refusal<ServerMessage>> {
        match self.state.accounts.check_session(&reader.token).await {
            Ok(Some(caller)) if caller == reader.caller => Ok(None),
            Ok(Some(caller)) => Ok(Some(Reader {
                caller,
                token: reader.token.clone(),
            })),
            Ok(None) => Err(signed_out()),
            Err(_) => Ok(None),
        }
    }

    /// Their own account's changes.
    async fn topics(&self, reader: &Reader) -> Vec<Uuid> {
        vec![reader.caller.account.uuid()]
    }

    /// `ready`: the app fetches what is current when it hears it.
    async fn snapshot(&self, reader: &Reader) -> Vec<ServerMessage> {
        vec![ServerMessage::Ready {
            account_id: reader.caller.account.uuid(),
        }]
    }

    /// The message as it is, without the crate's envelope: what
    /// `connectLive` reads.
    fn encode(&self, out: Outgoing<'_, Uuid, ServerMessage>) -> Option<String> {
        serde_json::to_string(out.message()).ok()
    }
}
