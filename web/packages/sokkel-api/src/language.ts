/**
 * The language an app speaks, chosen once when the page loads: the one the reader picked, kept in the
 * browser's storage, or else the first of the browser's languages the app speaks, or else the
 * fallback. Picking another keeps it and loads the page again, so every word, including those a
 * module read when it loaded, is in the new language.
 *
 * @module
 */

/** How an app's languages are recognized and written. */
export interface LanguageOptions<Language extends string> {
    /** The languages that the app speaks, as their tags: `['en', 'nb']`. */
    languages: readonly Language[]
    /** The language to use when no other one matches. */
    fallback: Language
    /**
     * Other first parts of a browser's tags that mean one of the languages, such as `no` and `nn`
     * for `nb`. Each language's own tag is recognized without this.
     */
    aliases?: Readonly<Record<string, Language>>
    /**
     * The region for a language's numbers and dates when the browser names none: `{ nb: 'nb-NO' }`.
     */
    regions?: Readonly<Partial<Record<Language, string>>>
    /** The storage key that the chosen language is kept under. */
    storageKey: string
}

/** The language chosen for this page, and how to choose another. */
export interface LanguageChoice<Language extends string> {
    /** The language that this page speaks. */
    language: Language
    /**
     * The BCP 47 tag that numbers, money and dates are written in. It is the browser's own tag for
     * the language when it has one (`en-GB`), so that its region's rules apply. If not, it is the
     * language's region, or else the language.
     */
    locale: string
    /** This page's words, from one set per language. */
    inLanguage<W>(words: Readonly<Record<Language, W>>): W
    /** Keeps another language, and loads the page again in it. */
    choose(next: Language): void
}

/**
 * Words in the shape of an app's English words: a string wherever the English has one, and the same
 * phrase functions. Thus a translation that leaves a word out, or takes other arguments, does not
 * compile.
 *
 * @example
 * ```ts
 * const en = { hello: 'Hello', items: (n: number) => `${n} items` }
 * const nb: Translation<typeof en> = { hello: 'Hei', items: (n) => `${n} varer` }
 * ```
 */
export type Translation<T> = T extends string
    ? string
    : T extends (...args: infer A) => infer R
      ? (...args: A) => R extends string ? string : R
      : { readonly [K in keyof T]: Translation<T[K]> }

/** The browser's languages, the most wanted first. None outside a browser. */
export function browserLanguages(): readonly string[] {
    if (typeof navigator === 'undefined') return []
    return navigator.languages.length > 0 ? navigator.languages : [navigator.language]
}

function spoken<Language extends string>(tag: string, options: Pick<LanguageOptions<Language>, 'languages' | 'aliases'>): Language | undefined {
    const first = tag.toLowerCase().split('-')[0] ?? ''
    return options.languages.find((language) => language === first) ?? options.aliases?.[first]
}

/**
 * The language to speak. It is `picked` when that is one of the app's. If not, it is the first of
 * `preferred` that the app speaks, or else the fallback.
 *
 * @example
 * ```ts
 * const options = { languages: ['en', 'nb'] as const, fallback: 'en' as const, aliases: { no: 'nb' as const } }
 * detectLanguage(options, null, ['de-DE', 'no-NO']) // 'nb'
 * detectLanguage(options, 'en', ['nb-NO']) // 'en'
 * ```
 */
export function detectLanguage<Language extends string>(
    options: Pick<LanguageOptions<Language>, 'languages' | 'fallback' | 'aliases'>,
    picked: string | null,
    preferred: readonly string[],
): Language {
    const kept = options.languages.find((language) => language === picked)
    if (kept !== undefined) return kept
    for (const tag of preferred) {
        const language = spoken(tag, options)
        if (language !== undefined) return language
    }
    return options.fallback
}

/**
 * The locale to write `language` in. It is the first of `preferred` in that language with a region.
 * If there is none, it is the language's region from `regions`, or else the language's tag itself.
 *
 * @example
 * ```ts
 * localeFor({ languages: ['en', 'nb'], regions: { nb: 'nb-NO' } }, 'nb', ['nb']) // 'nb-NO'
 * localeFor({ languages: ['en', 'nb'] }, 'en', ['en-GB']) // 'en-GB'
 * ```
 */
export function localeFor<Language extends string>(
    options: Pick<LanguageOptions<Language>, 'languages' | 'aliases' | 'regions'>,
    language: Language,
    preferred: readonly string[],
): string {
    return preferred.find((tag) => spoken(tag, options) === language && tag.includes('-')) ?? options.regions?.[language] ?? language
}

function readStored(key: string): string | null {
    try {
        return typeof localStorage === 'undefined' ? null : localStorage.getItem(key)
    } catch {
        return null
    }
}

/**
 * Chooses this page's language once, from storage and the browser, and sets `<html lang>` to it.
 * Call it when the module loads, and export what it gives.
 *
 * @example
 * ```ts
 * export const { language, locale, inLanguage, choose } = chooseLanguage({
 *     languages: ['en', 'nb'],
 *     fallback: 'en',
 *     aliases: { no: 'nb', nn: 'nb' },
 *     regions: { en: 'en-US', nb: 'nb-NO' },
 *     storageKey: 'shop.language',
 * })
 * ```
 */
export function chooseLanguage<Language extends string>(options: LanguageOptions<Language>): LanguageChoice<Language> {
    const preferred = browserLanguages()
    const language = detectLanguage(options, readStored(options.storageKey), preferred)
    if (typeof document !== 'undefined') document.documentElement.lang = language
    return {
        language,
        locale: localeFor(options, language, preferred),
        inLanguage: (words) => words[language],
        choose(next) {
            if (next === language) return
            try {
                localStorage.setItem(options.storageKey, next)
            } catch {
                return
            }
            location.reload()
        },
    }
}
