/**
 * The live feed: one WebSocket to `/api/live` while the app is signed in. The client is
 * `@winterop-com/sokkel-api`'s: the handshake carries this app's session cookie, the first message
 * says so (an `auth` without a token), and it hands every message the server
 * sends to the app, and reconnects with a growing pause when the connection drops. The server says
 * `ready` on each connect, and the app fetches what is current then, so nothing is replayed.
 */
import { liveUrl, type LiveStatus } from '@winterop-com/sokkel-api'
import { useLive as useFeed } from '@winterop-com/sokkel-api/react'

import { CLIENT } from './client'
import type { components } from './schema'

export type ServerMessage = components['schemas']['ServerMessage']
export type ClientMessage = components['schemas']['ClientMessage']
export type { LiveStatus }

/** Where the feed is, on the page's own host, naming this app so its cookie counts. */
const feedUrl = () => liveUrl(`/api/live?client=${CLIENT}`)

/** The first message: the session is in the handshake's cookie, so no token. */
const auth = (): ClientMessage => ({ type: 'auth' })

/**
 * The live feed for as long as the calling component is mounted and `account` (the signed-in
 * account's id) is set: every message goes to `onMessage` (the latest one given). `status` says
 * whether it is open. A new account opens a new feed.
 */
export function useLive(account: string | null, onMessage: (message: ServerMessage) => void) {
    return useFeed<ServerMessage, ClientMessage>(account, onMessage, { url: feedUrl, auth })
}
