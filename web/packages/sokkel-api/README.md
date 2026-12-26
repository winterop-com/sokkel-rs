# @winterop-com/sokkel-api

The client half of the API of a sokkel server, for apps on sokkel-ui. It has:

- a typed fetch client
- errors as RFC 9457 problems
- the signed-in session
- the live feed
- the reader's language and sokkel-ui's word catalogs
- money in minor units
- files behind the session's token
- telemetry from the browser

It knows nothing of any one product. The app brings its generated types, its codes, its languages
and its words.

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

It is TypeScript source, ESM. The main entry has no React in it. The hooks are in
`@winterop-com/sokkel-api/react`, with React 19 as an optional peer.

## Install

It is published to GitHub Packages, as sokkel-ui is. First, point the `@winterop-com` scope there.
For this you need an `.npmrc` with `@winterop-com:registry=https://npm.pkg.github.com`, and a token
that may read packages in `NODE_AUTH_TOKEN`. Then add the dependency:

```json
{ "dependencies": { "@winterop-com/sokkel-api": "0.10.0" } }
```

It is TypeScript. The bundler (Vite) and the type checker of the app read it as it is.

## The client

`createApiClient` is an [openapi-fetch](https://openapi-ts.dev/openapi-fetch/) client. Its types are
the `paths` that `openapi-typescript` generates from the OpenAPI document of the server. Every
request carries the bearer token of the session (read at each request) and a request id. If a
request that carried a token gets a 401, the client reports it, so the app can sign out.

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

`unwrap` gives the data of a result, or throws a `ProblemError` (below). To choose the message of
the error, give `unwrap` a function. For example, the function can give the words for the code in
the reader's language. If an app makes its own openapi-fetch client, `sessionMiddleware` signs
requests in the same way, as a middleware.

## Problems

A sokkel server (`sokkel-problems`) answers a failure as `application/problem+json`:

```json
{ "type": "about:blank", "title": "Not Found", "status": 404, "detail": "No such order.", "code": "not_found" }
```

with `instance` and field `errors` (`{ pointer, detail, code? }`) when there are some. The `code` is
the contract that an app branches on. `detail` is words for people.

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

`ProblemError<Code>` has `status`, `code`, `message`, `fieldErrors` and the whole `problem`. If the
body of a failure is not a problem (the error page of a proxy), it becomes one. Its code is
`unknown`, and its detail names the status (`unknownProblem`). To type the codes, subclass it in the
app (`class ApiError extends ProblemError<Code> {}`) and throw that.

## The session

A session is the bearer token and the person it belongs to (`{ token, me }`). It is kept in
`localStorage` under the app's own key, so two apps on one origin keep their own.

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

`setKey` moves the store to another key, for an app that gets its name after the store is made.

A store on the `localStorage` of the browser follows the other tabs. If a person signs out or signs
in as another account in one tab, each other tab reads the session again and tells its listeners.

### A session in a cookie

A server can keep the session in an `HttpOnly` cookie. No script on the page can read the cookie, so
an injected script cannot take it. The page then holds no token. It keeps only who is signed in, and
the browser sends the cookie with every request to its own origin.

```ts
export const sessions = createSessionStore<Me>({ key: 'shop.admin.session' })
export const api = createApiClient<paths>({
    cookieSession: true, // a 401 to any request means the session ended
    headers: { 'X-Client': 'admin' }, // names the app, so another site cannot send a request the cookie counts on
    onUnauthorized: () => sessions.set(null),
})

sessions.set({ me }) // after signing in: no token
```

A cookie goes with every request to the server, and this includes a request that another site
starts. Thus the server must guard against such requests, with:

- `SameSite=Strict` on the cookie
- a header of its own that the page sends. A form on another site cannot set it, and a script there
  cannot set it without the server's consent
- a check of where each request came from

`sokkel-accounts` has both halves for an axum server, as the template uses them. `SessionCookie` is
the cookie, which counts only with `X-Client`. `CrossSiteGuard` refuses what the page of another
site sends.

The handshake of the live feed carries the cookie too. Give `useLive` the id of the account as its
key, and an `auth` that leaves the token out.

`deviceLabel()` is the browser's user agent, cut to 120 characters, as a label for a new session.

## The live feed

Each app has one WebSocket. Each message is a JSON object with a `type`. With `envelope`, messages
are in `sokkel-live`'s envelope (see below).

1. The client sends `{"type":"auth","token":"..."}` first.
2. The server answers `{"type":"ready",...}`, then what is current, then every change.
3. If the token is refused, the answer is `{"type":"error","code":"unauthorized",...}`, and the feed
   closes permanently.
4. A dropped connection opens again after a pause. The pause starts at `minDelay` (500 ms) and
   doubles up to `maxDelay` (15 s), with a quarter of jitter either way. After the server is ready
   again, the pause starts from the beginning. The server sends what is current on each connect, so
   nothing is replayed.
5. The server may send some close codes to every client at once. These are going away (1001, a
   server that stops) and behind (1013, sent to all of its clients when it lost messages itself).
   They add a random time up to `spread` (5 s) to the first pause. Thus the clients come back at
   different times, not together.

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

`ServerMessage` and `ClientMessage` are the app's unions, usually generated from the OpenAPI
document. The rest is optional:

- `heartbeat: { every, message }` sends a message every `every` ms while open, for proxies that
  close idle sockets.
- `silence: ms` reconnects when nothing has come for that long. Use it only for a server that sends
  something at least that often.
- `topics: { subscribe, unsubscribe }` gives the messages for a server with topics.
  `live.subscribe(topic)` then subscribes now and after every reconnect.
- `envelope: true` reads a server that writes `sokkel-live`'s envelope
  (`{"topic":...,"seq":...,"kind":...,"payload":...}`). The `kind` tells messages apart, and the
  token goes as `{"kind":"auth","payload":{"token":...}}`. If the `seq` of a message is not one more
  than the last on its topic, the client drops the feed and opens it again. The server then sends
  what is current, so the app does not continue with missed messages. `LiveEnvelope` types the
  messages:

  ```ts
  type ServerMessage =
      | (LiveEnvelope & { kind: 'ready'; payload: { account_id: string } })
      | (LiveEnvelope & { kind: 'order'; payload: { order: Order } })
  ```

- `auth`, `isReady` and `isRefused` change the first message and how the answers are read.
- `socket: (url) => LiveSocket` opens the socket. Tests give it a fake.

In React, `useLive(token, onMessage, options)` from `/react` keeps the feed open while the component
is mounted and `token` is set. It gives `{ status, send }`.

## Files behind the token

An `<img src>` (or a `<video>`, or a link) cannot send the bearer token of the session. Thus it
cannot show a file that the server keeps behind the token. `useFileUrl(api, path, options?)` from
`/react` fetches the file as a blob through the client, with its token and a request id. It gives an
object URL that the element can use:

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

- `url` is the object URL of the file after the file has come. It is null while loading, after a
  failure, and with no `path`.
- `error` is a `ProblemError` when the server refused (a 401 also reaches the client's
  `onUnauthorized`). It is the fetch's own error when the client could not reach the server.
  `options.message` picks the words of the error, as `unwrap`'s second argument does.
- When the component unmounts or `path` (or `api`) changes, the URL is revoked. If a fetch still
  runs then, it is aborted. Thus the old file never shows in place of the new one.

The file is fetched once per `path`, and a new token does not fetch it again. If a file must follow
the account, key the component by the account (`<Avatar key={session.me.id} ... />`).

## Language

The language is chosen once, when the page loads. The choice is the first of these that exists:

1. the language that the reader picked (kept in storage)
2. the first of the browser's languages that the app speaks
3. the fallback

If the reader picks another language, the page reloads. Thus every word is in the new language, and
this includes words read at module load.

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

`locale` is the browser's own tag for the language when it has one (`en-GB`), so the habits of its
region apply. `detectLanguage` and `localeFor` are the same choice as pure functions.

## Word catalogs

sokkel-ui and its parts ship their words as JSON catalogs per language (`messages/nb.json`).
`loadMessages` fetches the catalogs of the chosen language and merges them into what
`LocaleProvider` takes. A later catalog wins. Write each import out, so the bundler makes a chunk
per language:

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

`decimals` defaults to the browser's (`browserDecimals`). If the server lists the decimals of its
currencies, pass those: browsers differ from ISO 4217 for a few currencies. Never use the browser's
guess to turn a typed price into minor units.

## Telemetry

`createTracer` records OpenTelemetry spans for the page load, its uncaught errors, the interactions
of the person and every API call. It sends them in batches as OTLP over HTTP (JSON) to `url`. When
you give it to `createApiClient`, it puts a W3C `traceparent` on each request. Thus the server's
work for a call joins the trace of the call. The calls made while an interaction runs (`tracer.run`)
are its children.

```ts
const tracer = createTracer({ url: import.meta.env.VITE_OTLP_TRACES_URL, service: 'shop', version: '1.4.0' })
tracer.pageLoad()
tracer.watchErrors()
const api = createApiClient<paths>({ token: () => sessions.get()?.token, tracer })

button.onclick = () => tracer.run('place order', () => api.POST('/api/orders', { body }))
```

- **Off without a `url`.** The tracer then records nothing, and requests carry no `traceparent`.
- **Send it to the page's own origin**, such as `/otlp/v1/traces`. Make the server of the app pass
  it to the collector, as it passes `/api` to the server. Then you need no CORS answer, and the
  credentials of the collector stay with the web server, never in the page.
- **Batches** go every five seconds (`every`) and when the page is hidden or closed, with `fetch`'s
  `keepalive`. A batch that cannot be sent is dropped, and the app never sees the failure.
- **Sampling** (`sample`, from 0 to 1) is decided where a trace begins. If a trace is not sampled, a
  call in it says so in its `traceparent`, so the server records none of it either.
- **No async context in browsers:** if two interactions run at the same time, they share the span of
  the later one.

## What is not here

- Endpoints, generated types and codes: these are the app's own.
- A loader for the currency list of a server: its endpoint is the app's. Pass the decimals to
  `formatMoney`.
- Translations of problem codes: this is the app's table, given to `problemWords`.
- Retries of requests, caching and query state: this is the app's query layer (TanStack Query, for
  one).

## Development

```sh
bun run check   # tsc, oxlint, and the tests (bun test)
```
