/**
 * What each refusal the API answers with says, by its code (`docs/api.md`). In English the server's
 * own message is shown, since it can name the field or the count; another language gives each code
 * its words here, and a code it leaves out falls back to the server's message too.
 */
import { type Problem, problemWords } from '@winterop-com/sokkel-api'

import { LANGUAGE, type Language } from './language'

/** Every code the API answers a refusal with, as `docs/api.md` lists them. */
export const PROBLEM_CODES = [
    'bad_request',
    'bad_title',
    'too_long',
    'bad_character',
    'bad_email',
    'weak_password',
    'unauthorized',
    'bad_credentials',
    'forbidden',
    'cross_site',
    'not_found',
    'email_taken',
    'unknown_host',
    'locked_out',
    'internal',
] as const

export type ProblemCode = (typeof PROBLEM_CODES)[number]

/**
 * The words for each code, by language. English needs none; a language added later lists every
 * code (`Readonly<Record<ProblemCode, string>>`), so a new code without its words does not compile.
 */
const say = problemWords<Language, ProblemCode>(LANGUAGE, {})

/** What a refusal says in this page's language: its code's words, or the server's own message. */
export function problemMessage(problem: Pick<Problem, 'code' | 'detail'>): string {
    return say(problem)
}
