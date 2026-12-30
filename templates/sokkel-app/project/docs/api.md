The App Name API. Everything is JSON under `/api`. This reference is served at `/api/docs` when
`server.api_reference` is on, and its source document at `/api/openapi.json`.

## Signing in

Sign up or sign in (`POST /api/auth/sign-up`, `POST /api/auth/sign-in`) to get the token of a
session. Send it with each request as `Authorization: Bearer <token>`. A session ends when you sign
out (`POST /api/auth/sign-out`) or after 30 days without use.

A web app names itself in an `X-Client` header on every request (`X-Client: app`). A sign-up or
sign-in with this header puts the session in the cookie of that app (`app_name_session_app`:
`HttpOnly`, `SameSite=Strict`, sent to `/api` only). The answer then does not have the token, so no
script on the page can read it. The cookie counts only on a request that sends `X-Client` too, and a
sign-out clears it. If a bearer token is sent, it comes before the cookie.

The API refuses these requests with `cross_site`:

- a request that another site's page caused, if it may change something and has no bearer token.
  This includes sign-in. `Sec-Fetch-Site` shows such a request, or an `Origin` that is not this
  host.
- a WebSocket handshake whose `Origin` is not its `Host`.

The API answers no cross-origin (CORS) request, and must not start to: the guard of the cookie
relies on it.

## The live feed

`GET /api/live` is a WebSocket that tells an app about changes as they occur. Browsers cannot set
headers on a WebSocket, so the first message carries the token: `{"type":"auth","token":"..."}`. If
the session of a web app is in its cookie, the query names the app (`/api/live?client=app`), and the
first message is `{"type":"auth"}`.

The server answers `{"type":"ready",...}`. It then sends a `note` message for each note of yours
that is written after that. A refused token gets an `error` message with the code `unauthorized`,
and the socket closes. The same occurs, within half a minute, if the session of a feed ends while
the feed is open. If the server cannot look the session up, the socket closes with 1013 and without
an `error` message: connect again later. Nothing is replayed: after a reconnect, fetch what is
current. The messages are the `ServerMessage` and `ClientMessage` schemas.

## Errors

Every error is an RFC 9457 problem, sent as `application/problem+json`. It has `type`, `title`,
`status`, `detail` (words for people, which may change) and `code` (stable: what an app branches
on). Each code has one status.

| Code | Status | Meaning |
|---|---|---|
| `bad_request` | 400 | The body, query or path does not read |
| `bad_title` | 400 | A note's title is empty or longer than 120 characters |
| `too_long` | 400 | A note's text is longer than 2000 characters |
| `bad_character` | 400 | A note's title or text has the character U+0000 |
| `bad_email` | 400 | Not an email address |
| `weak_password` | 400 | A new password is under 10 characters |
| `unauthorized` | 401 | No session, or one that has ended |
| `bad_credentials` | 401 | The email or the password is wrong |
| `forbidden` | 403 | The account's roles do not allow it |
| `cross_site` | 403 | Another site's page caused the request |
| `not_found` | 404 | No such thing |
| `email_taken` | 409 | The email has an account already |
| `unknown_host` | 421 | The server does not answer that host (`server.allowed_hosts`) |
| `locked_out` | 429 | Too many wrong passwords lately; `Retry-After` says how long |
| `internal` | 500 | Something failed on the server; nothing was saved |
