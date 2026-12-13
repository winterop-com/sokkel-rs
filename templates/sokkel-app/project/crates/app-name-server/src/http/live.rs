//! The live feed: one WebSocket per open app, served by `sokkel-live`, so
//! the app hears of a change without polling. The app sends its token
//! first; the server answers `ready`, then each change to the account's
//! notes as it happens, from any device. A dropped connection reconnects
//! and is `ready` again; the app fetches what is current then, so nothing
//! is replayed.
//!
//! The crate drives the socket and fans each message out to the account's
//! open feeds (one topic per account, published by the handler that made
//! the change); `Readers` is this server's side: who may connect, which
//! topics they read, and how a message is written. The messages are
//! [`ServerMessage`] and [`ClientMessage`], written as they are (a `type`
//! field), which is what `@winterop-com/sokkel-api`'s `connectLive` reads.

use std::time::Duration;

use axum::extract::State;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use sokkel_accounts::postgres::Caller;
use sokkel_live::socket::{Feed, Refusal, Socket};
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
    /// The token was refused (`unauthorized`); the socket closes.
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
    /// The first message: the session's token.
    Auth {
        /// The bearer token from signing up or in.
        token: String,
    },
}

/// The live route.
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(live))
}

/// Open the live feed
///
/// A WebSocket that brings changes as they happen, so the app need not
/// poll. Send an `auth` message with the session's token within ten
/// seconds; the server answers `ready`, then a `note` message for each
/// note of yours written from then on. A wrong or missing token gets an
/// `error` with the code `unauthorized`, and the socket closes (1008). The
/// messages are the `ClientMessage` and `ServerMessage` schemas.
///
/// **Who:** a signed-in account, with the token in the first message.
#[utoipa::path(get, path = "/live", tag = "live",
    responses(
        (status = SWITCHING_PROTOCOLS, description = "The live feed, as a WebSocket"),
        (status = BAD_REQUEST, body = Problem, description = "The request is not a WebSocket upgrade (`bad_request`)"),
    ))]
async fn live(
    State(state): State<AppState>,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    match ws {
        Ok(ws) => Socket::new(state.live.clone(), Readers(state))
            .hello_within(HELLO_WITHIN)
            .upgrade(ws),
        Err(rejection) => ApiError::from(Problem::bad_request("bad_request", rejection.body_text()))
            .into_response(),
    }
}

/// This server's side of the live feed.
struct Readers(AppState);

impl Feed for Readers {
    /// An account: each account's changes go to its open feeds.
    type Topic = Uuid;
    type Message = ServerMessage;
    type Caller = Caller<Access>;

    async fn authenticate(
        &self,
        hello: Option<&str>,
    ) -> Result<Caller<Access>, Refusal<ServerMessage>> {
        let token = match hello.map(serde_json::from_str::<ClientMessage>) {
            Some(Ok(ClientMessage::Auth { token })) => token,
            _ => String::new(),
        };
        match self.0.accounts.authenticate(&token).await {
            Ok(Some(caller)) => Ok(caller),
            Ok(None) | Err(_) => Err(Refusal::new().with_message(ServerMessage::Error {
                code: "unauthorized".into(),
                message: "Sign in first.".into(),
            })),
        }
    }

    /// Their own account's changes.
    async fn topics(&self, caller: &Caller<Access>) -> Vec<Uuid> {
        vec![caller.account.uuid()]
    }

    /// `ready`: the app fetches what is current when it hears it.
    async fn snapshot(&self, caller: &Caller<Access>) -> Vec<ServerMessage> {
        vec![ServerMessage::Ready {
            account_id: caller.account.uuid(),
        }]
    }

    /// The message as it is, without the crate's envelope: what
    /// `connectLive` reads.
    fn encode(&self, out: Outgoing<'_, Uuid, ServerMessage>) -> Option<String> {
        serde_json::to_string(out.message()).ok()
    }
}
