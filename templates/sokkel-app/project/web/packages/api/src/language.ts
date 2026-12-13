/**
 * The language the app speaks, chosen once when the page loads: one picked before (kept in the
 * browser's storage), or else the first of the browser's languages the app speaks, or else English.
 * Words, numbers and dates follow it. The choosing is `@winterop-com/sokkel-api`'s; the languages
 * are this app's.
 *
 * English is the only language for now. To add one: add its tag to `Language` and `LANGUAGES`,
 * its words beside each `words.ts` (`words.nb.ts`, say, typed as `Translation<typeof ENGLISH>` so
 * a missing word does not compile), its entry in each `inLanguage` call, its problem words in
 * `problems.ts`, and sokkel-ui's catalog for it in `SOKKEL_WORDS` below.
 */
import { type Catalog, chooseLanguage, loadMessages, type Messages, type Translation } from '@winterop-com/sokkel-api'

/** The languages the app speaks. */
export type Language = 'en'

/** Each language as it names itself, for a picker. */
export const LANGUAGES: readonly { value: Language; label: string }[] = [{ value: 'en', label: 'English' }]

const choice = chooseLanguage<Language>({
    languages: LANGUAGES.map((each) => each.value),
    fallback: 'en',
    regions: { en: 'en-US' },
    storageKey: 'app-name.language',
})

/** The language this page speaks. */
export const LANGUAGE: Language = choice.language

/**
 * The BCP 47 tag numbers and dates are written in: the browser's own tag for the language when it
 * has one (`en-GB`), so its region's habits hold, or else the language's usual region.
 */
export const LOCALE: string = choice.locale

/** This page's words, from one set per language. */
export const inLanguage = choice.inLanguage

export type { Messages, Translation }

/**
 * sokkel-ui's own words, by language. English needs none: it is what the parts say by default.
 * Another language imports its catalog, written out so the bundler makes a chunk of it:
 * `nb: () => import('@winterop-com/sokkel-ui/messages/nb.json')`.
 */
const SOKKEL_WORDS: Catalog<Language> = {}

/** sokkel-ui's words in the chosen language, fetched before the app first renders; none for English. */
export function loadSokkelWords(): Promise<Messages | undefined> {
    return loadMessages(LANGUAGE, [SOKKEL_WORDS])
}
