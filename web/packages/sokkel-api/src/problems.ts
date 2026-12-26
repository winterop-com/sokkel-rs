/**
 * Errors as a sokkel server sends them: RFC 9457 problem details (`application/problem+json`) with a
 * stable `code` to branch on and a `detail` for people, as `sokkel-problems` writes them.
 *
 * @module
 */

/** The media type that a problem is sent as. */
export const PROBLEM_CONTENT_TYPE = 'application/problem+json'

/** The code for a failure whose answer was not a problem, such as a proxy's error page. */
export const UNKNOWN_CODE = 'unknown'

/** What is wrong with one field of a request, in a problem's `errors`. */
export interface FieldError {
    /** Where the field is: a JSON Pointer into the request body, such as `#/email`. */
    pointer: string
    /** What is wrong with it, in words for people. */
    detail: string
    /** A stable code for what is wrong, such as `bad_email`, when there is one. */
    code?: string
}

/**
 * An error that the server answered with. `Code` is the app's union of the codes that its API
 * documents. It is `string` when the app does not name them.
 *
 * @example
 * ```ts
 * type Code = 'not_found' | 'email_taken'
 * const problem: Problem<Code> = { type: 'about:blank', title: 'Conflict', status: 409, detail: 'Taken.', code: 'email_taken' }
 * ```
 */
export interface Problem<Code extends string = string> {
    /**
     * A URI that names the kind of problem. It is `about:blank` when the status and `code` say
     * everything.
     */
    type: string
    /** A short summary of the kind of problem. */
    title: string
    /** The HTTP status, repeated. */
    status: number
    /** What went wrong, in words for people. Show it; do not parse it. */
    detail: string
    /** Stable and machine-readable, such as `not_found`. A client branches on it. */
    code: Code
    /** A URI that names this occurrence of the problem. */
    instance?: string
    /** What is wrong with each field of the request, when the problem is in fields. */
    errors?: FieldError[]
}

function isFieldError(value: unknown): value is FieldError {
    if (typeof value !== 'object' || value === null) return false
    const field = value as Record<string, unknown>
    return typeof field.pointer === 'string' && typeof field.detail === 'string' && (field.code === undefined || typeof field.code === 'string')
}

/**
 * Whether `value` has a problem's shape. It must have `type`, `title`, `status`, `detail` and
 * `code`. If it has `instance` and `errors`, they must be well-formed. This does not check that the
 * app knows the code.
 *
 * @example
 * ```ts
 * isProblem({ type: 'about:blank', title: 'Not Found', status: 404, detail: 'No such order.', code: 'not_found' }) // true
 * isProblem({ message: 'nope' }) // false
 * ```
 */
export function isProblem(value: unknown): value is Problem {
    if (typeof value !== 'object' || value === null) return false
    const body = value as Record<string, unknown>
    return (
        typeof body.type === 'string' &&
        typeof body.title === 'string' &&
        typeof body.status === 'number' &&
        typeof body.detail === 'string' &&
        typeof body.code === 'string' &&
        (body.instance === undefined || typeof body.instance === 'string') &&
        (body.errors === undefined || (Array.isArray(body.errors) && body.errors.every(isFieldError)))
    )
}

/**
 * The problem in a response, or null when the response succeeded or its body is not a problem. The
 * body is read from a clone, so you can still read the response after that.
 *
 * @example
 * ```ts
 * const response = await fetch('/api/orders/2')
 * const problem = await problemOf<'not_found'>(response)
 * if (problem?.code === 'not_found') showMissing()
 * ```
 */
export async function problemOf<Code extends string = string>(response: Response): Promise<Problem<Code> | null> {
    if (response.ok) return null
    const type = response.headers.get('content-type') ?? ''
    if (!type.includes('json')) return null
    try {
        const body: unknown = await response.clone().json()
        return isProblem(body) ? (body as Problem<Code>) : null
    } catch {
        return null
    }
}

/**
 * The problem for a failed answer whose body was not one. It has the code {@link UNKNOWN_CODE}, the
 * status's text as its title, and a detail that names the status.
 *
 * @example
 * ```ts
 * unknownProblem(502, 'Bad Gateway').detail // 'The server answered 502.'
 * ```
 */
export function unknownProblem(status: number, statusText = ''): Problem<typeof UNKNOWN_CODE> {
    return { type: 'about:blank', title: statusText, status, detail: `The server answered ${status}.`, code: UNKNOWN_CODE }
}

/**
 * A problem as an `Error`, for a `throw` that a query layer can catch. Check
 * `instanceof ProblemError`, then branch on `code` and show `message`. The message is the problem's
 * `detail`, unless another is given. Another can be the code's words in the reader's language
 * ({@link problemWords}).
 *
 * @example
 * ```ts
 * try {
 *     await save()
 * } catch (error) {
 *     if (error instanceof ProblemError && error.code === 'email_taken') markEmail(error.message)
 *     else throw error
 * }
 * ```
 */
export class ProblemError<Code extends string = string> extends Error {
    /** The problem as the server sent it, or {@link unknownProblem} when it sent none. */
    readonly problem: Problem<Code | typeof UNKNOWN_CODE>

    constructor(problem: Problem<Code | typeof UNKNOWN_CODE>, message: string = problem.detail) {
        super(message)
        this.name = 'ProblemError'
        this.problem = problem
    }

    /** The HTTP status. */
    get status(): number {
        return this.problem.status
    }

    /** The problem's stable code, or {@link UNKNOWN_CODE}. */
    get code(): Code | typeof UNKNOWN_CODE {
        return this.problem.code
    }

    /** What is wrong with each field, or an empty list. */
    get fieldErrors(): readonly FieldError[] {
        return this.problem.errors ?? []
    }
}

/**
 * A function that gives a problem's words in `language`. They are the code's own words from `table`
 * when it has them. If not, they are the server's `detail`, which can name a field or a count. A
 * language that is not in the table, such as the one that the server writes in, always shows the
 * detail.
 *
 * @example
 * ```ts
 * const say = problemWords('nb', { nb: { not_found: 'Fant det ikke.' } })
 * say({ code: 'not_found', detail: 'No such order.' }) // 'Fant det ikke.'
 * say({ code: 'conflict', detail: 'Taken.' }) // 'Taken.'
 * ```
 */
export function problemWords<Language extends string, Code extends string = string>(
    language: Language,
    table: Readonly<Partial<Record<Language, Readonly<Partial<Record<Code, string>>>>>>,
): (problem: Pick<Problem, 'code' | 'detail'>) => string {
    const words = table[language] as Readonly<Record<string, string | undefined>> | undefined
    return (problem) => words?.[problem.code] ?? problem.detail
}
