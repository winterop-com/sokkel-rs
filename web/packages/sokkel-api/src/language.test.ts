import { describe, expect, test } from 'bun:test'

import { detectLanguage, localeFor } from './language'

type Language = 'en' | 'nb' | 'fil'

const options = {
    languages: ['en', 'nb', 'fil'] as const,
    fallback: 'en' as const,
    aliases: { no: 'nb', nn: 'nb', tl: 'fil' } as const,
    regions: { en: 'en-US', nb: 'nb-NO', fil: 'fil-PH' } as const,
}

describe('detectLanguage', () => {
    test('a picked language wins', () => {
        expect(detectLanguage<Language>(options, 'fil', ['nb-NO'])).toBe('fil')
    })

    test('a picked value the app does not speak is ignored', () => {
        expect(detectLanguage<Language>(options, 'de', ['nb-NO'])).toBe('nb')
    })

    test('the first browser language spoken, by its tag or an alias', () => {
        expect(detectLanguage<Language>(options, null, ['de-DE', 'NO', 'en'])).toBe('nb')
        expect(detectLanguage<Language>(options, null, ['tl-PH'])).toBe('fil')
        expect(detectLanguage<Language>(options, null, ['fil'])).toBe('fil')
    })

    test('the fallback when none is spoken', () => {
        expect(detectLanguage<Language>(options, null, ['de-DE', 'sv'])).toBe('en')
        expect(detectLanguage<Language>(options, null, [])).toBe('en')
    })
})

describe('localeFor', () => {
    test("the browser's own tag for the language, with its region", () => {
        expect(localeFor<Language>(options, 'en', ['en-GB', 'en-US'])).toBe('en-GB')
        expect(localeFor<Language>(options, 'nb', ['no-NO'])).toBe('no-NO')
    })

    test("the language's region when the browser names none", () => {
        expect(localeFor<Language>(options, 'nb', ['nb', 'en-GB'])).toBe('nb-NO')
    })

    test('the language itself without a region', () => {
        expect(localeFor<Language>({ languages: options.languages }, 'fil', [])).toBe('fil')
    })
})
