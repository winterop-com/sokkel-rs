import { inLanguage, type Translation } from '@app-name/api'

/**
 * Every word the app says, in one place so it can be translated. English only for now; another
 * language is a file beside this one (`words.nb.ts`, exporting a `Translation<typeof ENGLISH>`) and
 * its entry below.
 */
const ENGLISH = {
    app: 'App Name',
    door: {
        eyebrow: 'Welcome to App Name',
        signInDescription: 'Sign in with your email and password.',
        signUpTitle: 'Make an account',
        signUpDescription: 'An email and a password of at least 10 characters.',
        email: 'Email',
        toSignUp: 'Make an account',
        toSignIn: 'I have an account',
        signUp: 'Make the account',
        signingUp: 'Making the account',
    },
    places: {
        notes: 'Notes',
    },
    notes: {
        title: 'Notes',
        description: 'Your notes, newest first. Only you see them; one written on another device shows up here as it is written.',
        empty: 'No notes yet. Write the first one above.',
        newNote: 'New note',
        newTitle: 'Title',
        newText: 'Text',
        newTextHint: 'Optional',
        write: 'Write the note',
        writing: 'Writing',
        notSaved: 'The note was not saved: the server did not answer. Try again.',
        columnTitle: 'Title',
        columnText: 'Text',
        columnWritten: 'Written',
    },
    server: {
        name: 'Server',
        degraded: 'Degraded',
        database: 'Database',
        databaseUp: 'up',
        databaseDown: 'down',
    },
    live: {
        name: 'Live',
        open: 'on',
        connecting: 'connecting',
        closed: 'off',
    },
    admin: 'admin',
    notFound: 'Not found',
    signOutFailed: 'You are still signed in: the server did not confirm the sign-out. Try again.',
}

export type Words = Translation<typeof ENGLISH>

export const WORDS: Words = inLanguage({ en: ENGLISH })
