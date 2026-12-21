# @winterop-com/sokkel-api

The client half of a sokkel server's API, for apps on sokkel-ui: a typed fetch client, errors as
RFC 9457 problems, the signed-in session, the live feed, the reader's language and sokkel-ui's word
catalogs, money in minor units, files behind the session's token, and telemetry from the browser. It knows nothing of any one product: the app brings its
generated types, its codes, its languages and its words.

- [Install](#install)
- [The client](#the-client)
- [Problems](#problems)
- [The session](#the-session)
- [The live feed](#the-live-feed)
- [Files behind the token](#files-behind-the-token)
- [Language](#language)
- [Word catalogs](#word-catalogs)
- [Money](#money)
- [Telemetry](#telemetry)
- [What is not here](#what-is-not-here)

TypeScript source, ESM. The main entry has no React in it; the hooks are in
`@winterop-com/sokkel-api/react`, with React 19 as an optional peer.

## Install

It is published to GitHub Packages, as sokkel-ui is. With the `@winterop-com` scope pointed there
(an `.npmrc` with `@winterop-com:registry=https://npm.pkg.github.com` and a token that may read
packages in `NODE_AUTH_TOKEN`):

```json
{ "dependencies": { "@winterop-com/sokkel-api": "0.7.1" } }
```

It is TypeScript, read by the app's bundler (Vite) and type checker as it is.

## The client

`createApiClient` is an [openapi-fetch](https://openapi-ts.dev/openapi-fetch/) client typed by the
`paths` that `openapi-typescript` generates from the server's OpenAPI document. Every request carries
the session's bearer token (read at each request) and a request id, and a 401 to a request that
carried a token is reported, so the app can sign out.

```ts
import { createApiClient, unwrap } from '@winterop-com/sokkel-api'

import type { paths } from './schema'

export const api = createApiClient<paths>({
    token: () => sessions.get()?.token, // none: no Authorization header
    onUnauthorized: () => sessions.set(null), // the session has ended
    // baseUrl: '' (the page's origin), credentials: 'same-origin', requestId: a random UUID,
    // requestIdHeader: 'X-Request-Id'; requestId: false sends none
})

const order = unwrap(await api.GET('/api/orders/{id}', { params: { path: { id } } }))
```

`unwrap` gives a result's data, or throws a `ProblemError` (below). Give it a function to choose the
error's message, such as the code's words in the reader's language. `sessionMiddleware` is the same
signing as a middleware, for an app that makes its own openapi-fetch client.

## Problems

A sokkel server (`sokkel-problems`) answers a failure as `application/problem+json`:

```json
{ "type": "about:blank", "title": "Not Found", "status": 404, "detail": "No such order.", "code": "not_found" }
```

with `instance` and field `errors` (`{ pointer, detail, code? }`) when there are some. The `code` is
the contract an app branches on; `detail` is words for people.

```ts
import { isProblem, type Problem, ProblemError, problemOf, problemWords } from '@winterop-com/sokkel-api'

type Code = 'not_found' | 'email_taken' // the codes the app's API documents

isProblem(body) // the shape, checked
const problem = await problemOf<Code>(response) // null for a success or a body that is not a problem

try {
    unwrap(await api.POST('/api/accounts', { body }))
} catch (error) {
    if (error instanceof ProblemError && error.code === 'email_taken') markEmail(error.message)
}

// The code's words in the reader's language, or the server's detail when there are none.
const say = problemWords<'en' | 'nb', Code>(language, { nb: { not_found: 'Fant det ikke.' } })
unwrap(result, say)
```

`ProblemError<Code>` has `status`, `code`, `message`, `fieldErrors` and the whole `problem`. A
failure whose body is not a problem (a proxy's error page) becomes one with the code `unknown` and a
detail naming the status (`unknownProblem`). To type the codes, subclass it in the app
(`class ApiError extends ProblemError<Code> {}`) and throw that.

## The session

A session is the bearer token and who it belongs to (`{ token, me }`), kept in `localStorage` under
the app's own key, so two apps on one origin keep their own.

```ts
import { createSessionStore, deviceLabel } from '@winterop-com/sokkel-api'
import { useStoredSession } from '@winterop-com/sokkel-api/react'

export const sessions = createSessionStore<Me>({ key: 'shop.admin.session' }) // idOf: me => me.id by default

sessions.set({ token, me }) // after signing in; set(null) signs out
sessions.onAccountChange(() => queries.clear()) // signing in, out, or in as someone else
sessions.keep(freshMe) // keeps a newer `me` only if it is still the account signed in
const asked = sessions.accountNow() // compare when the answer comes back

function Header() {
    const session = useStoredSession(sessions) // re-renders on change
}
```

`setKey` moves the store to another key, for an app that learns its name after the store is made.

### A session in a cookie

A server can keep the session in an `HttpOnly` cookie, which no script on the page can read, so an
injected one cannot take it. The page then holds no token: it keeps only who is signed in, and the
browser sends the cookie with every request to its own origin.

```ts
export const sessions = createSessionStore<Me>({ key: 'shop.admin.session' })
export const api = createApiClient<paths>({
    cookieSession: true, // a 401 to any request means the session ended
    headers: { 'X-Client': 'admin' }, // names the app, so another site cannot send a request the cookie counts on
    onUnauthorized: () => sessions.set(null),
})

sessions.set({ me }) // after signing in: no token
```

A cookie goes with every request to the server, a request another site starts included, so the
server must guard against that: `SameSite=Strict` on the cookie, a header of its own the page sends,
which a form on another site cannot set and its script cannot either without the server's consent,
and a check of where each request came from. `sokkel-accounts` has both halves for an axum server:
`SessionCookie` (the cookie, counting only with `X-Client`) and `CrossSiteGuard` (refusing what
another site's page sends), as the template uses them.
The live feed's handshake carries the cookie too: give `useLive` the account's id as its key and an
`auth` that leaves the token out.
`deviceLabel()` is the browser's user agent, cut to 120 characters, as a label for a new session.

## The live feed

One WebSocket per app, each message a JSON object with a `type` (or, with `envelope`, in `sokkel-live`'s
envelope; see below):

1. The client sends `{"type":"auth","token":"..."}` first.
2. The server answers `{"type":"ready",...}`, then what is current, then every change.
3. A refused token is answered `{"type":"error","code":"unauthorized",...}`, and the feed closes for good.
4. A dropped connection opens again after a pause that starts at `minDelay` (500 ms) and doubles up
   to `maxDelay` (15 s), with a quarter of jitter either way; the pause starts over once the server
   is ready again. The server sends what is current on each connect, so nothing is replayed.
5. A close the server may send every client at once, going away (1001, a server stopping) or behind
   (1013, which it sends all of its clients when it lost messages itself), adds a random time up to
   `spread` (5 s) to the first pause, so the clients come back spread out rather than together.

```ts
import { connectLive, liveUrl } from '@winterop-com/sokkel-api'

const live = connectLive<ServerMessage, ClientMessage>({
    url: () => liveUrl('/api/live'), // wss:// on an https page
    token: () => sessions.get()?.token, // none closes the feed
    onMessage: (message) => {
        if (message.type === 'order') keepOrder(message.order)
    },
    onStatus: (status) => show(status), // 'connecting' | 'open' | 'closed'
})
live.send({ type: 'position', position }) // false when not open
live.close()
```

`ServerMessage` and `ClientMessage` are the app's unions, usually generated from the OpenAPI document.
The rest is optional:

- `heartbeat: { every, message }` sends a message every `every` ms while open, for proxies that close
  idle sockets.
- `silence: ms` reconnects when nothing has come for that long; only for a server that sends
  something at least that often.
- `topics: { subscribe, unsubscribe }` gives the messages for a server with topics;
  `live.subscribe(topic)` then subscribes now and after every reconnect.
- `envelope: true` reads a server that writes `sokkel-live`'s envelope
  (`{"topic":...,"seq":...,"kind":...,"payload":...}`): messages are told apart by `kind`, the token
  goes as `{"kind":"auth","payload":{"token":...}}`, and a message whose `seq` is not one more than
  the last on its topic drops the feed and opens it again, so the server sends what is current
  instead of the app carrying on past messages it missed. `LiveEnvelope` types the messages:

  ```ts
  type ServerMessage =
      | (LiveEnvelope & { kind: 'ready'; payload: { account_id: string } })
      | (LiveEnvelope & { kind: 'order'; payload: { order: Order } })
  ```

- `auth`, `isReady` and `isRefused` change the first message and how the answers are read.
- `socket: (url) => LiveSocket` opens the socket; tests hand it a fake.

In React, `useLive(token, onMessage, options)` from `/react` keeps the feed open while mounted and
`token` is set, and gives `{ status, send }`.

## Files behind the token

An `<img src>` (or a `<video>`, or a link) cannot send the session's bearer token, so it cannot show
a file the server keeps behind it. `useFileUrl(api, path, options?)` from `/react` fetches the file
as a blob through the client, with its token and a request id, and gives an object URL the element
can use:

```tsx
import { useFileUrl } from '@winterop-com/sokkel-api/react'

function Avatar({ path }: { path: string | null }) {
    const photo = useFileUrl(api, path) // the file's path as the server gives it; null fetches nothing
    if (photo.error !== null) return <p>{photo.error.message}</p>
    if (photo.loading) return <Spinner />
    return photo.url === null ? null : <img src={photo.url} alt="" />
}
```

It gives `{ url, loading, error }`:

- `url` is the file's object URL once it has come, and null while loading, after a failure, and
  with no `path`.
- `error` is a `ProblemError` when the server refused (a 401 also reaches the client's
  `onUnauthorized`), or the fetch's own error when the server could not be reached.
  `options.message` picks the error's words, as `unwrap`'s second argument does.
- The URL is revoked when the component unmounts or `path` (or `api`) changes, and a fetch still
  under way then is aborted, so the old file never shows in place of the new one.

The file is fetched once per `path`; a new token does not fetch it again. To have a file follow the
account, key the component by it (`<Avatar key={session.me.id} ... />`).

## Language

The language is chosen once, when the page loads: the one the reader picked (kept in storage), or
the first of the browser's languages the app speaks, or the fallback. Picking another reloads the
page, so every word is in the new language, those read at module load included.

```ts
import { chooseLanguage, type Translation } from '@winterop-com/sokkel-api'

type Language = 'en' | 'nb'

export const { language, locale, inLanguage, choose } = chooseLanguage<Language>({
    languages: ['en', 'nb'],
    fallback: 'en',
    aliases: { no: 'nb', nn: 'nb' }, // other tags that mean a language
    regions: { en: 'en-US', nb: 'nb-NO' }, // for numbers and dates when the browser names no region
    storageKey: 'shop.language',
})

const en = { hello: 'Hello', items: (n: number) => `${n} items` }
const nb: Translation<typeof en> = { hello: 'Hei', items: (n) => `${n} varer` } // must match en's shape
export const WORDS = inLanguage({ en, nb })
```

`locale` is the browser's own tag for the language when it has one (`en-GB`), so its region's habits
hold. `detectLanguage` and `localeFor` are the same choice as pure functions.

## Word catalogs

sokkel-ui and its parts ship their words as JSON catalogs per language (`messages/nb.json`).
`loadMessages` fetches those of the chosen language and merges them, a later catalog winning, into
what `LocaleProvider` takes. Write each import out, so the bundler makes a chunk per language:

```tsx
import { type Catalog, loadMessages } from '@winterop-com/sokkel-api'

const core: Catalog<Language> = {
    nb: () => import('@winterop-com/sokkel-ui/messages/nb.json'),
}
const maps: Catalog<Language> = {
    nb: () => import('@winterop-com/sokkel-ui-maps/messages/nb.json'),
}
const charts: Catalog<Language> = {
    nb: () => import('@winterop-com/sokkel-ui-charts/messages/nb.json'),
}

const messages = await loadMessages(language, [core, maps, charts]) // undefined for English
root.render(<LocaleProvider locale={locale} messages={messages}>...</LocaleProvider>)
```

## Money

Money on the wire is `{ minor, currency }`: whole minor units of an ISO 4217 currency, as
`sokkel-money` sends it.

```ts
import { formatMoney, money, sumMoney, toMajor, toMinor } from '@winterop-com/sokkel-api'

formatMoney(money(12950, 'EUR'), { locale: 'en-US' }) // '€129.50'
formatMoney(money(12900, 'EUR'), { locale: 'en-US' }) // '€129', whole amounts drop the decimals
formatMoney(amount, { locale, decimals: 3, keepDecimals: true })
sumMoney(amounts, 'EUR') // throws on another currency
toMinor(12.5, 2) // 1250, for a typed amount
```

`decimals` defaults to the browser's (`browserDecimals`). Where the server lists its currencies'
decimals, pass those: browsers differ from ISO 4217 for a few currencies, and a typed price must
never be turned into minor units with the browser's guess.

## Telemetry

`createTracer` records the page's load, its uncaught errors, the person's interactions and every API
call as OpenTelemetry spans, and sends them in batches as OTLP over HTTP (JSON) to `url`. Given to
`createApiClient`, it puts a W3C `traceparent` on each request, so the server's work for a call
joins the call's trace; the calls made while an interaction runs (`tracer.run`) are its children.

```ts
const tracer = createTracer({ url: import.meta.env.VITE_OTLP_TRACES_URL, service: 'shop', version: '1.4.0' })
tracer.pageLoad()
tracer.watchErrors()
const api = createApiClient<paths>({ token: () => sessions.get()?.token, tracer })

button.onclick = () => tracer.run('place order', () => api.POST('/api/orders', { body }))
```

- **Off without a `url`.** The tracer then records nothing, and requests carry no `traceparent`.
- **Send it to the page's own origin**, such as `/otlp/v1/traces`, and have what serves the app pass
  it to the collector, as it passes `/api` to the server: no CORS answer is needed, and the
  collector's credentials stay with the web server, never in the page.
- **Batches** go every five seconds (`every`) and as the page is hidden or closed, with `fetch`'s
  `keepalive`; a batch that cannot be sent is dropped, and the app never sees it fail.
- **Sampling** (`sample`, from 0 to 1) is decided where a trace begins; a call in a trace not
  sampled says so in its `traceparent`, so the server records none of it either.
- **No async context in browsers:** two interactions running at once share the later one's span.

## What is not here

- Endpoints, generated types and codes: each app's own.
- Loading a server's currency list: its endpoint is the app's; pass the decimals to `formatMoney`.
- Translations of problem codes: the app's table, given to `problemWords`.
- Retrying requests, caching and query state: the app's query layer (TanStack Query, for one).

## Development

```sh
bun run check   # tsc, oxlint, and the tests (bun test)
```
