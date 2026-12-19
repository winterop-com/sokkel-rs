import { health, listNotes, type NewNote, useLive, writeNote } from '@app-name/api'
import { type QueryClient, useMutation, useQuery, useQueryClient } from '@tanstack/react-query'

/** The service's health, asked every half minute. */
export function useHealth() {
    return useQuery({ queryKey: ['health'], queryFn: () => health(), refetchInterval: 30_000, retry: false })
}

/** Your notes, newest first. */
export function useNotes() {
    return useQuery({ queryKey: ['notes'], queryFn: () => listNotes() })
}

/** Writes a note, then asks for the notes again. */
export function useWriteNote() {
    const client = useQueryClient()
    return useMutation({
        mutationFn: (note: NewNote) => writeNote(note),
        onSuccess: () => client.invalidateQueries({ queryKey: ['notes'] }),
    })
}

/**
 * The live feed while signed in: when a note is written on any device, or after a reconnect
 * (`ready`, since what was missed is not replayed), the notes are fetched again. A list request
 * already on its way may have been answered before the note was written, so it is cancelled first
 * (TanStack Query would otherwise reuse it while the list has no data yet), and fetched anew.
 * Gives the feed's status.
 */
export function useLiveNotes(account: string | null) {
    const client = useQueryClient()
    const { status } = useLive(account, (message) => {
        if (message.type === 'note' || message.type === 'ready') void fetchNotesAgain(client)
    })
    return status
}

async function fetchNotesAgain(client: QueryClient): Promise<void> {
    await client.cancelQueries({ queryKey: ['notes'] })
    await client.invalidateQueries({ queryKey: ['notes'] })
}
