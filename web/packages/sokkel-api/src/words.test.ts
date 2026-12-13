import { describe, expect, test } from 'bun:test'

import { type Catalog, loadMessages } from './words'

type Language = 'en' | 'nb' | 'fil'

const core: Catalog<Language> = {
    nb: () => Promise.resolve({ default: { 'core.close': 'Lukk', 'core.open': 'Åpne' } }),
    fil: () => Promise.resolve({ default: { 'core.close': 'Isara' } }),
}
const maps: Catalog<Language> = {
    nb: () => Promise.resolve({ default: { 'maps.zoom': 'Zoom inn' } }),
}
const own: Catalog<Language> = {
    nb: () => Promise.resolve({ 'core.open': 'Åpne nå' }),
}

describe('loadMessages', () => {
    test('merges every catalog with the language, a later word winning', async () => {
        expect(await loadMessages<Language>('nb', [core, maps, own])).toEqual({
            'core.close': 'Lukk',
            'core.open': 'Åpne nå',
            'maps.zoom': 'Zoom inn',
        })
    })

    test('skips a catalog without the language', async () => {
        expect(await loadMessages<Language>('fil', [core, maps])).toEqual({ 'core.close': 'Isara' })
    })

    test('is undefined when no catalog has the language', async () => {
        expect(await loadMessages<Language>('en', [core, maps])).toBeUndefined()
        expect(await loadMessages<Language>('nb', [])).toBeUndefined()
    })

    test('fetches only the language asked for', async () => {
        const asked: string[] = []
        const counted: Catalog<Language> = {
            nb: () => (asked.push('nb'), Promise.resolve({})),
            fil: () => (asked.push('fil'), Promise.resolve({})),
        }
        await loadMessages<Language>('fil', [counted])
        expect(asked).toEqual(['fil'])
    })

    test('fails when a catalog fails to load', async () => {
        const broken: Catalog<Language> = { nb: () => Promise.reject(new Error('offline')) }
        await expect(loadMessages<Language>('nb', [core, broken])).rejects.toThrow('offline')
    })
})
