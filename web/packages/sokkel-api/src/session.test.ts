import { describe, expect, test } from 'bun:test'

import { createSessionStore, type SessionStorage } from './session'

interface Me {
    id: string
    name: string
}

function memory(): SessionStorage & { items: Map<string, string> } {
    const items = new Map<string, string>()
    return {
        items,
        getItem: (key) => items.get(key) ?? null,
        setItem: (key, value) => void items.set(key, value),
        removeItem: (key) => void items.delete(key),
    }
}

const ana = { token: 't-1', me: { id: 'a', name: 'Ana' } }
const ben = { token: 't-2', me: { id: 'b', name: 'Ben' } }

describe('createSessionStore', () => {
    test('keeps the session in storage and reads it back', () => {
        const storage = memory()
        createSessionStore<Me>({ key: 'shop.session', storage }).set(ana)
        expect(createSessionStore<Me>({ key: 'shop.session', storage }).get()).toEqual(ana)
        createSessionStore<Me>({ key: 'shop.session', storage }).set(null)
        expect(storage.items.has('shop.session')).toBe(false)
    })

    test('keeps a session held in a cookie, with no token, and nothing secret in storage', () => {
        const storage = memory()
        const store = createSessionStore<Me>({ key: 'shop.session', storage })
        store.set({ me: ana.me })
        expect(store.accountNow()).toBe('a')
        expect(store.get()?.token).toBeUndefined()
        expect(storage.items.get('shop.session')).toBe(JSON.stringify({ me: ana.me }))
    })

    test('tells listeners of every change, and account listeners only of another account', () => {
        const store = createSessionStore<Me>({ key: 'k', storage: memory() })
        const changes: string[] = []
        store.subscribe(() => changes.push('change'))
        const stop = store.onAccountChange(() => changes.push('account'))
        store.set(ana)
        store.set({ ...ana, token: 't-3' })
        store.set(ben)
        stop()
        store.set(null)
        expect(changes).toEqual(['change', 'account', 'change', 'change', 'account', 'change'])
    })

    test('keeps a newer me for the account signed in, and drops one for another', () => {
        const store = createSessionStore<Me>({ key: 'k', storage: memory() })
        store.set(ana)
        expect(store.keep({ id: 'a', name: 'Ana B.' })).toBe(true)
        expect(store.get()?.me.name).toBe('Ana B.')
        expect(store.keep({ id: 'b', name: 'Ben' })).toBe(false)
        expect(store.accountNow()).toBe('a')
    })

    test('follows a change that another tab makes in the storage of the browser', () => {
        // Two tabs of one browser: two stores on one `localStorage`.
        const storage = memory()
        const page = globalThis as { localStorage?: SessionStorage }
        page.localStorage = storage
        try {
            const here = createSessionStore<Me>({ key: 'shop.session' })
            const other = createSessionStore<Me>({ key: 'shop.session' })
            const changes: string[] = []
            here.subscribe(() => changes.push('change'))
            here.onAccountChange(() => changes.push('account'))
            // The browser tells each other tab what changed, and in which storage.
            const told = (key: string | null, storageArea: SessionStorage = storage) => dispatchEvent(Object.assign(new Event('storage'), { key, storageArea }))

            other.set(ana)
            told('shop.session')
            expect(here.get()).toEqual(ana)
            other.set(ben)
            told('shop.session')
            expect(here.accountNow()).toBe('b')
            expect(changes).toEqual(['change', 'account', 'change', 'account'])

            // Another key and another storage do not hold the session of this store.
            other.set(null)
            told('shop.language')
            told('shop.session', memory())
            expect(here.accountNow()).toBe('b')
            // A cleared storage has no key.
            told(null)
            expect(here.get()).toBeNull()
            expect(changes).toEqual(['change', 'account', 'change', 'account', 'change', 'account'])

            // The store follows the key that it has now.
            here.setKey('shop.other')
            storage.setItem('shop.other', JSON.stringify(ana))
            told('shop.session')
            expect(here.get()).toBeNull()
            told('shop.other')
            expect(here.get()).toEqual(ana)
        } finally {
            delete page.localStorage
        }
    })

    test('a store with a storage of its own does not follow the events of the browser', () => {
        const storage = memory()
        const here = createSessionStore<Me>({ key: 'shop.session', storage })
        storage.setItem('shop.session', JSON.stringify(ana))
        dispatchEvent(Object.assign(new Event('storage'), { key: 'shop.session', storageArea: storage }))
        expect(here.get()).toBeNull()
    })

    test('moves to another key, reading what is kept there', () => {
        const storage = memory()
        storage.setItem('admin.session', JSON.stringify(ben))
        const store = createSessionStore<Me>({ key: 'shop.session', storage })
        expect(store.get()).toBeNull()
        store.setKey('admin.session')
        expect(store.get()).toEqual(ben)
    })

    test('a broken stored session reads as signed out', () => {
        const storage = memory()
        storage.setItem('k', '{not json')
        expect(createSessionStore<Me>({ key: 'k', storage }).get()).toBeNull()
    })

    test('takes the account id from elsewhere when told', () => {
        const store = createSessionStore<{ uid: string }>({ key: 'k', storage: memory(), idOf: (me) => me.uid })
        store.set({ token: 't', me: { uid: 'u-1' } })
        expect(store.accountNow()).toBe('u-1')
    })
})
