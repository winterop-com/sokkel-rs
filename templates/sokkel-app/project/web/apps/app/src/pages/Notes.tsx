import { ApiError, LOCALE, type Note } from '@app-name/api'
import { DataTable, type DataColumn } from '@winterop-com/sokkel-ui/DataTable'
import { PageHeader } from '@winterop-com/sokkel-ui/PageHeader'
import { PageState } from '@winterop-com/sokkel-ui/PageState'
import { Callout } from '@winterop-com/sokkel-ui/Callout'
import { Button } from '@winterop-com/sokkel-ui/primitives/button'
import { RelativeTime } from '@winterop-com/sokkel-ui/RelativeTime'
import { Section } from '@winterop-com/sokkel-ui/Section'
import { TextField } from '@winterop-com/sokkel-ui/TextField'
import { useState } from 'react'

import { useNotes, useWriteNote } from '../server'
import { WORDS } from '../words'

const W = WORDS.notes

const COLUMNS: DataColumn<Note>[] = [
    { id: 'title', header: W.columnTitle, width: 'minmax(10rem,1fr)', cell: (note) => note.title, sortValue: (note) => note.title },
    { id: 'text', header: W.columnText, width: 'minmax(12rem,2fr)', cell: (note) => note.text, stack: 'line' },
    {
        id: 'written',
        header: W.columnWritten,
        width: 'content',
        cell: (note) => <RelativeTime date={note.written_at} locale={LOCALE} />,
        sortValue: (note) => note.written_at,
        stack: 'secondary',
    },
]

/** Your notes, as a table, with a form to write another over it. */
export function Notes() {
    const notes = useNotes()
    const list = notes.data ?? []
    return (
        <>
            <PageHeader title={W.title} description={W.description} />
            <NewNote />
            <PageState
                loading={notes.isPending}
                error={notes.isError ? notes.error.message : undefined}
                onRetry={() => void notes.refetch()}
                empty={list.length === 0}
                emptyMessage={W.empty}
            >
                <DataTable columns={COLUMNS} rows={list} rowKey={(note) => note.id} defaultSort={{ column: 'written', direction: 'desc' }} />
            </PageState>
        </>
    )
}

/** The form for a new note; a refusal is shown on the field it is about. */
function NewNote() {
    const write = useWriteNote()
    const [title, setTitle] = useState('')
    const [text, setText] = useState('')
    // A refusal is the server's, with a code, and shown on its field; any other failure (the
    // server did not answer) is shown over the button.
    const refusal = write.error instanceof ApiError ? write.error : undefined
    const failed = write.isError && refusal === undefined
    const send = () =>
        write.mutate(
            { title, text },
            {
                onSuccess: () => {
                    setTitle('')
                    setText('')
                },
            },
        )
    return (
        <Section title={W.newNote} variant="boxed" className="mb-6">
            <form
                className="flex flex-col gap-3"
                onSubmit={(event) => {
                    event.preventDefault()
                    send()
                }}
            >
                <TextField
                    id="note-title"
                    label={W.newTitle}
                    value={title}
                    onValueChange={setTitle}
                    required
                    error={refusal?.code === 'bad_title' ? refusal.message : undefined}
                />
                <TextField
                    id="note-text"
                    label={W.newText}
                    hint={W.newTextHint}
                    value={text}
                    onValueChange={setText}
                    multiline
                    rows={3}
                    error={refusal !== undefined && refusal.code !== 'bad_title' ? refusal.message : undefined}
                />
                {failed && <Callout tone="critical">{W.notSaved}</Callout>}
                <div>
                    <Button type="submit" disabled={write.isPending}>
                        {write.isPending ? W.writing : W.write}
                    </Button>
                </div>
            </form>
        </Section>
    )
}
