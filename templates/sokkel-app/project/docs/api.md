The App Name API. Everything is JSON under `/api`; this reference is served at `/api/docs`, and
the document it is drawn from at `/api/openapi.json`.

## Signing in

Sign up or in (`POST /api/auth/sign-up`, `POST /api/auth/sign-in`) to get a session's token, and
send it with each request as `Authorization: Bearer <token>`. A session ends when signed out
(`POST /api/auth/sign-out`) or after 30 days unused.

A web app names itself in an `X-Client` header on every request (`X-Client: app`). Signing up or
in with it puts the session in that app's cookie (`app_name_session_app`: `HttpOnly`,
`SameSite=Strict`, sent to `/api` only) and leaves the token out of the answer, so no script on
the page can read it; the cookie counts only on a request that sends `X-Client` too, and signing
out clears it. A bearer token, when one is sent, comes before the cookie.

A request another site's page caused (`Sec-Fetch-Site`, or an `Origin` that is not this host)
that may change something and has no bearer token is refused with `cross_site`, signing in
included; so is a WebSocket handshake whose `Origin` is not its `Host`. The API answers no
cross-origin (CORS) request, and must not start to: the cookie's guard relies on it.

## The live feed

`GET /api/live` is a WebSocket that tells an app of changes as they happen. Browsers cannot set
headers on one, so the token comes in the first message, `{"type":"auth","token":"..."}`, or, for
a web app whose session is in its cookie, the app is named in the query (`/api/live?client=app`)
and the first message is `{"type":"auth"}`; the
server answers `{"type":"ready",...}`, then a `note` message for each note of yours written from
then on. A refused token gets an `error` message with the code `unauthorized`, and the socket
closes; so does a feed whose session ends while it is open, within half a minute. Nothing is
replayed: after a reconnect, fetch what is current. The messages are the `ServerMessage` and
`ClientMessage` schemas.

## Errors

Every error is an RFC 9457 problem, sent as `application/problem+json`: `type`, `title`,
`status`, `detail` (words for people, which may change) and `code` (stable: what an app branches
on). Each code has one status.

| Code | Status | Meaning |
|---|---|---|
| `bad_request` | 400 | The body, query or path does not read |
| `bad_title` | 400 | A note's title is empty or longer than 120 characters |
| `too_long` | 400 | A note's text is longer than 2000 characters |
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
