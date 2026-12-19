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
