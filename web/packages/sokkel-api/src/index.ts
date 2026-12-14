/**
 * The client half of a sokkel server's API, for apps on sokkel-ui: a typed fetch client, problem+json
 * errors, the signed-in session, the live feed, the reader's language and sokkel-ui's word catalogs,
 * and money in minor units. React hooks are in `@winterop-com/sokkel-api/react`.
 *
 * @module
 */
export {
    type ApiClientOptions,
    createApiClient,
    type FetchResult,
    newRequestId,
    problemIn,
    REQUEST_ID_HEADER,
    sessionMiddleware,
    unwrap,
} from './client'
export {
    type FieldError,
    isProblem,
    type Problem,
    PROBLEM_CONTENT_TYPE,
    ProblemError,
    problemOf,
    problemWords,
    UNKNOWN_CODE,
    unknownProblem,
} from './problems'
export { createSessionStore, deviceLabel, type Session, type SessionStorage, type SessionStore, type SessionStoreOptions } from './session'
export {
    backoff,
    connectLive,
    type LiveConnection,
    type LiveEnvelope,
    type LiveEnvelopeOut,
    type LiveIn,
    type LiveMessage,
    type LiveOptions,
    type LiveOut,
    type LiveSocket,
    type LiveSocketFactory,
    type LiveStatus,
    liveUrl,
} from './live'
export {
    browserLanguages,
    chooseLanguage,
    detectLanguage,
    type LanguageChoice,
    type LanguageOptions,
    localeFor,
    type Translation,
} from './language'
export { type Catalog, loadMessages, type Messages } from './words'
export { browserDecimals, formatMoney, money, type Money, type MoneyFormat, sumMoney, toMajor, toMinor } from './money'
