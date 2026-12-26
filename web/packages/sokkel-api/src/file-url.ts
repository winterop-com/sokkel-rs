/**
 * The load `useFileUrl` starts, kept apart from React so it can be tested. Only its types are
 * exported, from `@winterop-com/sokkel-api/react`.
 *
 * @module
 */
import type { Client } from 'openapi-fetch'

import { type FetchResult, unwrap } from './client'
import type { Problem, UNKNOWN_CODE } from './problems'

/** A file as `useFileUrl` gives it: an object URL for `<img src>`, and the state of its fetch. */
export interface FileUrl {
    /**
     * The file's object URL after it is fetched. Null while it loads, after a failure, and with no
     * file.
     */
    url: string | null
    /** Whether the file is being fetched. */
    loading: boolean
    /**
     * Why the file is not available: a `ProblemError` when the server refused, or the fetch's own
     * error.
     */
    error: Error | null
}

/** How `useFileUrl` reads a failure. */
export interface FileUrlOptions {
    /**
     * The words of a refusal's `ProblemError`, as for `unwrap`. Without it, they are the problem's
     * `detail`.
     */
    message?: (problem: Problem<string | typeof UNKNOWN_CODE>) => string
}

/** Makes and revokes object URLs: `URL.createObjectURL` and `URL.revokeObjectURL` unless a test gives others. */
export interface ObjectUrls {
    create: (blob: Blob) => string
    revoke: (url: string) => void
}

const browserObjectUrls: ObjectUrls = {
    create: (blob) => URL.createObjectURL(blob),
    revoke: (url) => URL.revokeObjectURL(url),
}

/** The one call `loadFileUrl` makes on the client, whatever its typed paths. */
interface BlobClient {
    GET: (path: string, init: { parseAs: 'blob'; signal: AbortSignal }) => Promise<FetchResult<Blob>>
}

function asError(error: unknown): Error {
    return error instanceof Error ? error : new Error(String(error))
}

/**
 * Fetches `path` as a blob through `api`, so it carries the client's token and request id, and hands
 * `show` the file's object URL or the error. The function it returns stops the load: it aborts a fetch
 * still under way, revokes the URL if one was made, and nothing reaches `show` after it.
 */
export function loadFileUrl<Paths extends object>(
    api: Client<Paths>,
    path: string,
    show: (file: FileUrl) => void,
    options: FileUrlOptions = {},
    objects: ObjectUrls = browserObjectUrls,
): () => void {
    const controller = new AbortController()
    const client = api as unknown as BlobClient
    let url: string | null = null
    const load = async () => {
        try {
            const result = await client.GET(path, { parseAs: 'blob', signal: controller.signal })
            if (controller.signal.aborted) return
            // A success with no body (204) is an empty file.
            const blob = unwrap(result, options.message) ?? new Blob()
            url = objects.create(blob)
            show({ url, loading: false, error: null })
        } catch (error) {
            if (controller.signal.aborted) return
            show({ url: null, loading: false, error: asError(error) })
        }
    }
    void load()
    return () => {
        controller.abort()
        if (url !== null) objects.revoke(url)
        url = null
    }
}

/** A file the hook was shown, and what it was for: the client it came through and its path. */
export interface Loaded {
    api: object
    path: string
    file: FileUrl
}

const NO_FILE: FileUrl = { url: null, loading: false, error: null }
const LOADING: FileUrl = { url: null, loading: true, error: null }

/**
 * What the hook gives for `api` and `path`, given the file it was last shown. A file loaded for
 * another path or client is revoked, or is about to be once React runs the old load's cleanup, so it
 * is never handed out: the new one is loading.
 */
export function fileFor(loaded: Loaded | null, api: object, path: string | null): FileUrl {
    if (path === null) return NO_FILE
    if (loaded === null || loaded.api !== api || loaded.path !== path) return LOADING
    return loaded.file
}
