/**
 * The feed `useLive` opens, kept apart from React so its guard can be tested. Not exported from the
 * package.
 *
 * @module
 */
import { connectLive, type LiveConnection, type LiveIn, type LiveOptions, type LiveOut, type LiveStatus } from './live'

/** What the hook rendered last: the token, and the handler given with it. */
export interface Rendered<In extends LiveIn> {
    token: string | null
    onMessage: (message: In) => void
}

/**
 * Opens the feed for `token`, handing its messages and status on only while the latest render is
 * still for that token. After a render with a new token, and before React runs the old feed's
 * cleanup, the old feed can still deliver: what it delivers then is dropped, so the new token's
 * handler never hears the old account's feed.
 */
export function openFeed<In extends LiveIn, Out extends LiveOut>(
    token: string,
    rendered: { readonly current: Rendered<In> },
    setStatus: (status: LiveStatus) => void,
    options: Omit<LiveOptions<In, Out>, 'token' | 'onMessage' | 'onStatus'>,
): LiveConnection<Out> {
    const current = () => rendered.current.token === token
    return connectLive<In, Out>({
        ...options,
        token: () => token,
        onMessage: (message) => {
            if (current()) rendered.current.onMessage(message)
        },
        onStatus: (status) => {
            if (current()) setStatus(status)
        },
    })
}
