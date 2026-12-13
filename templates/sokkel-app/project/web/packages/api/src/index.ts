/**
 * The typed client of the App Name API: the generated types (`make api` writes them from the
 * server's OpenAPI document), one fetch client that sends the session's token, the session itself,
 * kept in the browser's storage, and the live feed. The generic parts are
 * `@winterop-com/sokkel-api`'s; what is here names this app's routes, codes and languages.
 */
import { createApiClient, createSessionStore, deviceLabel, problemIn, ProblemError, type Session as StoredSession } from '@winterop-com/sokkel-api'
import { useStoredSession } from '@winterop-com/sokkel-api/react'

import { problemMessage, type ProblemCode } from './problems'
import type { components, paths } from './schema'

export type { components, paths }
export type Schemas = components['schemas']
export type Me = Schemas['Me']
export type Note = Schemas['Note']
export type NewNote = Schemas['NewNote']
export type Health = Schemas['Health']

/** A signed-in session: the bearer token and who it belongs to. */
export type Session = StoredSession<Me>

const sessions = createSessionStore<Me>({ key: 'app-name.session' })

export const getSession = sessions.get
export const setSession = sessions.set

/**
 * Call `listener` whenever the signed-in account changes: signing in, out, or as someone else. An
 * app clears what it fetched then, so the next account never sees the last one's data. Gives back
 * a function that stops it.
 */
export const onAccountChange = sessions.onAccountChange

/** The session, re-rendering when it changes. */
export function useSession(): Session | null {
    return useStoredSession(sessions)
}

/**
 * The API client. Paths are the server's, under `/api` on the same origin. A session the server no
 * longer knows signs the app out.
 */
export const api = createApiClient<paths>({ token: () => sessions.get()?.token, onUnauthorized: () => sessions.set(null) })

/** An error the API sent, for a `throw` an app's query layer can read: its status, its code, and its words. */
export class ApiError extends ProblemError<ProblemCode> {}

/** The data of an openapi-fetch result, or a thrown `ApiError` with the server's code and its words in this page's language. */
export function data<T>(result: { data?: T; error?: unknown; response: Response }): T {
    if (result.error !== undefined || result.data === undefined) {
        const problem = problemIn<ProblemCode>(result)
        throw new ApiError(problem, problemMessage(problem))
    }
    return result.data
}

/** Sign in with an email and a password, keeping the session. */
export async function signIn(email: string, password: string): Promise<Session> {
    const signed = data(await api.POST('/api/auth/sign-in', { body: { email, password, label: deviceLabel() } }))
    setSession(signed)
    return signed
}

/** Make an account and sign in to it, keeping the session. */
export async function signUp(email: string, password: string): Promise<Session> {
    const signed = data(await api.POST('/api/auth/sign-up', { body: { email, password, label: deviceLabel() } }))
    setSession(signed)
    return signed
}

/** End this session, here and on the server. */
export async function signOut(): Promise<void> {
    try {
        await api.POST('/api/auth/sign-out')
    } finally {
        setSession(null)
    }
}

/** The service's health: `ok`, or `degraded` when its database does not answer. */
export async function health(): Promise<Health> {
    return data(await api.GET('/api/health'))
}

/** Your notes, newest first. */
export async function listNotes(limit = 50): Promise<Note[]> {
    return data(await api.GET('/api/notes', { params: { query: { limit } } }))
}

/** Write a note. */
export async function writeNote(note: NewNote): Promise<Note> {
    return data(await api.POST('/api/notes', { body: note }))
}

export { problemMessage, PROBLEM_CODES, type ProblemCode } from './problems'
export { inLanguage, LANGUAGE, LANGUAGES, loadSokkelWords, LOCALE, type Language, type Messages, type Translation } from './language'
export { type ClientMessage, type LiveStatus, type ServerMessage, useLive } from './live'
