The App Name API. Everything is JSON under `/api`; this reference is served at `/api/docs`, and
the document it is drawn from at `/api/openapi.json`.

## Signing in

Sign up or in (`POST /api/auth/sign-up`, `POST /api/auth/sign-in`) to get a session's token, and
send it with each request as `Authorization: Bearer <token>`. A session ends when signed out
(`POST /api/auth/sign-out`) or after 30 days unused.

## The live feed

`GET /api/live` is a WebSocket that tells an app of changes as they happen. Browsers cannot set
headers on one, so the token comes in the first message, `{"type":"auth","token":"..."}`; the
server answers `{"type":"ready",...}`, then a `note` message for each note of yours written from
then on. A refused token gets an `error` message with the code `unauthorized`, and the socket
closes. Nothing is replayed: after a reconnect, fetch what is current. The messages are the
`ServerMessage` and `ClientMessage` schemas.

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
| `not_found` | 404 | No such thing |
| `email_taken` | 409 | The email has an account already |
| `locked_out` | 429 | Too many wrong passwords lately; `Retry-After` says how long |
| `internal` | 500 | Something failed on the server; nothing was saved |
