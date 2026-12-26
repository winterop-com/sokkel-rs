/**
 * The signed-in session, kept in the browser's storage under the app's own key: who it belongs to,
 * and the bearer token where the page holds one, with listeners for any change and for a change of
 * account.
 *
 * @module
 */

/**
 * A signed-in session: the account that it belongs to, as the server described it, and its bearer
 * token. The server can keep a session in an `HttpOnly` cookie, which no script can read. Such a
 * session has no token here. The browser sends the cookie, and the page keeps only who is signed
 * in.
 */
export interface Session<Me> {
    token?: string
    me: Me
}

/** Where a {@link SessionStore} keeps the session. The default is `localStorage`. */
export interface SessionStorage {
    getItem(key: string): string | null
    setItem(key: string, value: string): void
    removeItem(key: string): void
}

/** How {@link createSessionStore} keeps a session. */
export interface SessionStoreOptions<Me> {
    /** The storage key. Use one per app, so that two apps on one origin keep their own sessions. */
    key: string
    /** The account's id in `me`. The default is `me.id`. */
    idOf?: (me: Me) => string
    /**
     * Where it is kept. The default is the browser's `localStorage`, or only memory where there is
     * none. With the default, the store follows a change that another tab of the browser makes.
     */
    storage?: SessionStorage
}

/**
 * The session of one app, read from storage and kept there on every change. If another tab changes
 * the browser's `localStorage`, a store on it reads the session again and tells the listeners.
 */
export interface SessionStore<Me> {
    /** The session now, or null when signed out. */
    get(): Session<Me> | null
    /** Keeps a new session, or signs out with null, and tells the listeners. */
    set(next: Session<Me> | null): void
    /**
     * Keeps `me`, as the server sent it, for the account signed in now. An answer can come after a
     * sign-out, or after another account signed in. Such an answer belongs to the last account and
     * is dropped. Returns whether `me` was kept.
     */
    keep(me: Me): boolean
    /**
     * The id of the account signed in now, or null. Take it when a request starts, to know later
     * whether its answer is still wanted.
     */
    accountNow(): string | null
    /** Keeps the session under another key from now on, and reads what is kept there. */
    setKey(key: string): void
    /** Calls `listener` on every change of the session. Returns a function that stops it. */
    subscribe(listener: () => void): () => void
    /**
     * Calls `listener` when the signed-in account changes: a sign-in, a sign-out, or a sign-in as
     * another account. An app can then clear what it fetched. Returns a function that stops it.
     */
    onAccountChange(listener: () => void): () => void
}

function browserStorage(): SessionStorage | null {
    try {
        return typeof localStorage === 'undefined' ? null : localStorage
    } catch {
        return null
    }
}

/**
 * A session store for one app.
 *
 * @example
 * ```ts
 * const sessions = createSessionStore<Me>({ key: 'shop.admin.session' })
 * sessions.onAccountChange(() => queries.clear())
 * sessions.set({ token, me })
 * // A session in a cookie the server set: no token to keep.
 * sessions.set({ me })
 * ```
 */
export function createSessionStore<Me>(options: SessionStoreOptions<Me>): SessionStore<Me> {
    const idOf = options.idOf ?? ((me: Me) => (me as { id: string }).id)
    const storage = options.storage ?? browserStorage()
    let key = options.key
    const listeners = new Set<() => void>()
    const accountListeners = new Set<() => void>()

    const read = (): Session<Me> | null => {
        try {
            const raw = storage?.getItem(key) ?? null
            return raw === null ? null : (JSON.parse(raw) as Session<Me>)
        } catch {
            return null
        }
    }
    let current = read()

    const accountNow = () => (current === null ? null : idOf(current.me))

    const set = (next: Session<Me> | null) => {
        const before = accountNow()
        current = next
        try {
            if (next === null) storage?.removeItem(key)
            else storage?.setItem(key, JSON.stringify(next))
        } catch {
            // Storage full or refused: the session still holds for this page.
        }
        for (const listener of listeners) listener()
        if (accountNow() !== before) for (const listener of accountListeners) listener()
    }

    // Another tab of the browser changed the kept session, and the browser says so with a `storage`
    // event. The store reads the session again, so that this tab does not continue as the old account.
    if (options.storage === undefined && storage !== null && typeof addEventListener === 'function') {
        addEventListener('storage', (told: Event) => {
            const event = told as StorageEvent
            // No key: the other tab cleared the storage.
            if (event.storageArea !== storage || (event.key !== null && event.key !== key)) return
            const before = accountNow()
            const next = read()
            if (JSON.stringify(next) === JSON.stringify(current)) return
            current = next
            for (const listener of listeners) listener()
            if (accountNow() !== before) for (const listener of accountListeners) listener()
        })
    }

    return {
        get: () => current,
        set,
        keep(me) {
            const session = current
            if (session === null || idOf(session.me) !== idOf(me)) return false
            if (JSON.stringify(session.me) !== JSON.stringify(me)) set({ ...session, me })
            return true
        },
        accountNow,
        setKey(next) {
            key = next
            current = read()
        },
        subscribe(listener) {
            listeners.add(listener)
            return () => listeners.delete(listener)
        },
        onAccountChange(listener) {
            accountListeners.add(listener)
            return () => accountListeners.delete(listener)
        },
    }
}

/**
 * The device of a new session, for the label that a server keeps with it. It is the browser's
 * `userAgent`, cut to 120 characters.
 */
export function deviceLabel(): string {
    return typeof navigator === 'undefined' ? '' : navigator.userAgent.slice(0, 120)
}
