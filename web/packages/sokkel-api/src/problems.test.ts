import { describe, expect, test } from 'bun:test'

import { isProblem, PROBLEM_CONTENT_TYPE, ProblemError, problemOf, problemWords, unknownProblem } from './problems'

const notFound = { type: 'about:blank', title: 'Not Found', status: 404, detail: 'No such order.', code: 'not_found' }

function answer(status: number, body: string, type = PROBLEM_CONTENT_TYPE): Response {
    return new Response(body, { status, headers: { 'content-type': type } })
}

describe('isProblem', () => {
    test('takes the five members', () => {
        expect(isProblem(notFound)).toBe(true)
    })

    test('takes an instance and field errors', () => {
        const invalid = { ...notFound, status: 422, instance: '/orders/2', errors: [{ pointer: '#/email', detail: 'Not an email.', code: 'bad_email' }] }
        expect(isProblem(invalid)).toBe(true)
    })

    test('refuses a missing or mistyped member', () => {
        expect(isProblem({ ...notFound, code: undefined })).toBe(false)
        expect(isProblem({ ...notFound, status: '404' })).toBe(false)
        expect(isProblem({ ...notFound, errors: [{ pointer: '#/email' }] })).toBe(false)
        expect(isProblem({ message: 'nope' })).toBe(false)
        expect(isProblem(null)).toBe(false)
        expect(isProblem('not_found')).toBe(false)
    })
})

describe('problemOf', () => {
    test('reads a problem body and leaves the response readable', async () => {
        const response = answer(404, JSON.stringify(notFound))
        expect(await problemOf(response)).toEqual(notFound)
        expect(await response.json()).toEqual(notFound)
    })

    test('reads a problem sent as plain JSON', async () => {
        expect(await problemOf(answer(404, JSON.stringify(notFound), 'application/json'))).toEqual(notFound)
    })

    test('is null for a success, a page that is not JSON, and JSON that is not a problem', async () => {
        expect(await problemOf(answer(200, JSON.stringify(notFound)))).toBeNull()
        expect(await problemOf(answer(502, '<h1>Bad Gateway</h1>', 'text/html'))).toBeNull()
        expect(await problemOf(answer(500, '{"message":"boom"}', 'application/json'))).toBeNull()
        expect(await problemOf(answer(500, '{broken', 'application/json'))).toBeNull()
    })
})

describe('ProblemError', () => {
    test('carries the problem, its detail as the message unless given another', () => {
        const error = new ProblemError(notFound)
        expect(error).toBeInstanceOf(Error)
        expect([error.status, error.code, error.message, error.fieldErrors]).toEqual([404, 'not_found', 'No such order.', []])
        expect(new ProblemError(notFound, 'Fant det ikke.').message).toBe('Fant det ikke.')
    })

    test('an unknown problem names the status', () => {
        const error = new ProblemError(unknownProblem(502, 'Bad Gateway'))
        expect([error.code, error.message, error.problem.title]).toEqual(['unknown', 'The server answered 502.', 'Bad Gateway'])
    })
})

describe('problemWords', () => {
    const table = { nb: { not_found: 'Fant det ikke.' } }

    test('gives the code its words in the language', () => {
        expect(problemWords<'en' | 'nb'>('nb', table)(notFound)).toBe('Fant det ikke.')
    })

    test('falls back to the detail for a code or a language without words', () => {
        expect(problemWords<'en' | 'nb'>('nb', table)({ code: 'stale', detail: 'Changed first.' })).toBe('Changed first.')
        expect(problemWords<'en' | 'nb'>('en', table)(notFound)).toBe('No such order.')
    })
})
