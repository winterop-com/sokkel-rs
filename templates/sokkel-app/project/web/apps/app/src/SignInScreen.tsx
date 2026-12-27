import { signIn, signUp } from '@app-name/api'
import { Button } from '@winterop-com/sokkel-ui/primitives/button'
import { SignIn } from '@winterop-com/sokkel-ui/SignIn'
import { FlowLines, StreetRoute } from '@winterop-com/sokkel-ui/SignInArt'
import { NotebookPen } from 'lucide-react'
import { useState } from 'react'

import { SIGN_IN_ART } from './brand'
import { WORDS } from './words'

const W = WORDS.door

/** The way in: sign in with an email and a password, or make an account. */
export function SignInScreen() {
    const [mode, setMode] = useState<'in' | 'up'>('in')
    const [busy, setBusy] = useState(false)
    const [error, setError] = useState<string | undefined>()
    const up = mode === 'up'
    const switchTo = (next: 'in' | 'up') => {
        setError(undefined)
        setMode(next)
    }
    return (
        <SignIn
            key={mode}
            mark={<NotebookPen />}
            art={SIGN_IN_ART === 'flow-lines' ? <FlowLines seed={7} /> : <StreetRoute seed={7} />}
            name={WORDS.app}
            eyebrow={W.eyebrow}
            method="password"
            identifier="email"
            server={false}
            description={up ? W.signUpDescription : W.signInDescription}
            busy={busy}
            error={error}
            words={up ? { title: W.signUpTitle, email: W.email, submit: W.signUp, busy: W.signingUp } : { email: W.email }}
            onSubmit={(values) => {
                setError(undefined)
                setBusy(true)
                const email = values.user.trim()
                const done = up ? signUp(email, values.password) : signIn(email, values.password)
                done.catch((reason: unknown) => {
                    setBusy(false)
                    setError(reason instanceof Error ? reason.message : String(reason))
                })
            }}
            alternatives={
                <Button type="button" variant="outline" className="w-full" onClick={() => switchTo(up ? 'in' : 'up')}>
                    {up ? W.toSignIn : W.toSignUp}
                </Button>
            }
        />
    )
}
