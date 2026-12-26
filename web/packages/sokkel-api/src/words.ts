/**
 * Word catalogs, such as sokkel-ui's (`@winterop-com/sokkel-ui/messages/nb.json` and those of its
 * maps and charts), fetched for the chosen language before the app first renders and merged into the
 * one set of messages `LocaleProvider` takes.
 *
 * @module
 */

/** Message ids to words, as `LocaleProvider` takes them. */
export type Messages = Readonly<Record<string, string>>

/**
 * One catalog. For each language that it has, there is a function that fetches its words. This is
 * usually a dynamic `import()` of a JSON file, so that each language is its own chunk. The function
 * can give the import's module or the words themselves.
 */
export type Catalog<Language extends string> = Readonly<Partial<Record<Language, () => Promise<Messages | { default: Messages }>>>>

function isModule(value: Messages | { default: Messages }): value is { default: Messages } {
    return typeof (value as { default?: unknown }).default === 'object'
}

/**
 * The words of `catalogs` in `language`, merged. If two catalogs have the same word, the later
 * one's is used. The result is undefined when no catalog has the language, such as the one that the
 * parts speak by default. The catalogs are fetched at the same time.
 *
 * Write the imports in the catalogs in full, one per language. A bundler splits only an import that
 * it can read.
 *
 * @example
 * ```ts
 * const core: Catalog<'nb' | 'fil'> = {
 *     nb: () => import('@winterop-com/sokkel-ui/messages/nb.json'),
 *     fil: () => import('@winterop-com/sokkel-ui/messages/fil.json'),
 * }
 * const maps: Catalog<'nb' | 'fil'> = {
 *     nb: () => import('@winterop-com/sokkel-ui-maps/messages/nb.json'),
 *     fil: () => import('@winterop-com/sokkel-ui-maps/messages/fil.json'),
 * }
 * const messages = await loadMessages(language, [core, maps])
 * ```
 */
export async function loadMessages<Language extends string>(language: Language, catalogs: readonly Catalog<Language>[]): Promise<Messages | undefined> {
    const fetchers = catalogs.map((catalog) => catalog[language]).filter((fetch) => fetch !== undefined)
    if (fetchers.length === 0) return undefined
    const loaded = await Promise.all(fetchers.map((fetch) => fetch()))
    return Object.assign({}, ...loaded.map((each) => (isModule(each) ? each.default : each))) as Messages
}
