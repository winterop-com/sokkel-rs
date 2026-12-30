//! Notes, the example resource: each account writes and reads its own.
//! A handler reads the request, calls one use case of the domain, and
//! turns the result into JSON or a refusal into a problem.

use app_name_domain::use_cases::{self, Draft};
use app_name_domain::{AuthorId, NoteId};
use axum::extract::State;
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sokkel_accounts::axum::SignedIn;
use sokkel_accounts::postgres::Caller;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use super::error::{ApiResult, Problem};
use super::extract::{Json, Query};
use super::live::ServerMessage;
use crate::access::Access;
use crate::state::AppState;
use crate::store::PgNotes;

/// The notes routes.
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(list, write))
}

/// A note.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Note {
    /// The note's id.
    pub id: Uuid,
    /// Its title: 1 to 120 characters.
    pub title: String,
    /// Its text: at most 2000 characters, perhaps none.
    pub text: String,
    /// When it was written.
    pub written_at: DateTime<Utc>,
}

impl From<app_name_domain::Note> for Note {
    fn from(note: app_name_domain::Note) -> Note {
        Note {
            id: note.id.0,
            title: note.title.as_str().to_owned(),
            text: note.text.as_str().to_owned(),
            written_at: note.written_at,
        }
    }
}

/// A note to write.
#[derive(Deserialize, ToSchema)]
pub struct NewNote {
    /// Its title: 1 to 120 characters.
    pub title: String,
    /// Its text: at most 2000 characters; none when left out.
    #[serde(default)]
    pub text: String,
}

/// Which notes to list.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ListQuery {
    /// How many, newest first: 1 to 100, 50 when left out.
    pub limit: Option<u32>,
}

fn author(signed_in: &SignedIn<Caller<Access>>) -> AuthorId {
    AuthorId(signed_in.account.account.uuid())
}

/// List your notes
///
/// Your notes, newest first.
///
/// **Who:** a signed-in account, for its own notes.
#[utoipa::path(get, path = "/notes", tag = "notes", params(ListQuery), security(("bearer" = [])),
    responses(
        (status = OK, body = Vec<Note>, description = "Your notes, newest first"),
        (status = BAD_REQUEST, body = Problem, description = "The query does not read (`bad_request`)"),
    ))]
async fn list(
    State(state): State<AppState>,
    signed_in: SignedIn<Caller<Access>>,
    Query(query): Query<ListQuery>,
) -> ApiResult<Json<Vec<Note>>> {
    let mut notes = PgNotes::new(&state.db);
    let latest = use_cases::latest(&mut notes, author(&signed_in), query.limit.unwrap_or(50)).await?;
    Ok(Json(latest.into_iter().map(Note::from).collect()))
}

/// Write a note
///
/// Writes a note of yours. Your open live feeds hear of it as a `note`
/// message.
///
/// **Who:** a signed-in account.
#[utoipa::path(post, path = "/notes", tag = "notes", request_body = NewNote, security(("bearer" = [])),
    responses(
        (status = CREATED, body = Note, description = "The note, written"),
        (status = BAD_REQUEST, body = Problem, description = "An empty or too long title (`bad_title`), too long a text (`too_long`), a U+0000 in one of them (`bad_character`), or a body that does not read (`bad_request`)"),
    ))]
async fn write(
    State(state): State<AppState>,
    signed_in: SignedIn<Caller<Access>>,
    Json(body): Json<NewNote>,
) -> ApiResult<(StatusCode, Json<Note>)> {
    let draft = Draft {
        title: body.title,
        text: body.text,
    };
    let mut notes = PgNotes::new(&state.db);
    let note = use_cases::write(
        &mut notes,
        author(&signed_in),
        NoteId(Uuid::now_v7()),
        Utc::now(),
        &draft,
    )
    .await?;
    let note = Note::from(note);
    // Every open app of the author's hears of it, this one included.
    state.live.publish(
        &signed_in.account.account.uuid(),
        ServerMessage::Note { note: note.clone() },
    );
    Ok((StatusCode::CREATED, Json(note)))
}
