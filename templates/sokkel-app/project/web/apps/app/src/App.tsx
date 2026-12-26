import { signOut, useSession } from '@app-name/api'
import { AccountMenu } from '@winterop-com/sokkel-ui/AccountMenu'
import { Callout } from '@winterop-com/sokkel-ui/Callout'
import { NotFound } from '@winterop-com/sokkel-ui/NotFound'
import { Rail, type RailGroup } from '@winterop-com/sokkel-ui/Rail'
import { Page, Shell } from '@winterop-com/sokkel-ui/Shell'
import { StatusItem, StatusLine } from '@winterop-com/sokkel-ui/StatusLine'
import { StatusServer } from '@winterop-com/sokkel-ui/StatusServer'
import { TopBar } from '@winterop-com/sokkel-ui/TopBar'
import { NotebookPen, StickyNote } from 'lucide-react'
import { useState } from 'react'
import { useLocation, useNavigate } from 'react-router'

import { Notes } from './pages/Notes'
import { useHealth, useLiveNotes } from './server'
import { SignInScreen } from './SignInScreen'
import { WORDS } from './words'

/** The app: the sign-in screen until someone signs in, then the frame with its pages. */
export function App() {
    const session = useSession()
    return session === null ? <SignInScreen /> : <Frame />
}

function Frame() {
    const session = useSession()
    const navigate = useNavigate()
    const location = useLocation()
    const health = useHealth()
    const live = useLiveNotes(session?.me.id ?? null)
    const place = location.pathname.slice(1).split('/')[0] ?? ''
    const missing = !['', 'notes'].includes(place)
    // The server did not confirm a sign-out: the session stays, and the page says so.
    const [signOutFailed, setSignOutFailed] = useState(false)
    const leave = () => {
        setSignOutFailed(false)
        void signOut().then(
            () => navigate('/'),
            () => setSignOutFailed(true),
        )
    }

    const groups: RailGroup[] = [
        {
            id: 'main',
            entries: [{ id: 'notes', label: WORDS.places.notes, icon: StickyNote, href: '#/', active: place === '' || place === 'notes' }],
        },
    ]
    const home = { label: WORDS.app, href: '#/' }
    const trail = missing ? [home, { label: WORDS.notFound }] : [home, { label: WORDS.places.notes }]
    const state = health.isPending ? 'checking' : health.data?.status === 'ok' ? 'up' : health.isError ? 'down' : 'degraded'

    return (
        <Shell
            route={location.pathname}
            rail={
                <Rail
                    mark={<NotebookPen />}
                    markHref="#/"
                    name={WORDS.app}
                    groups={groups}
                    foot={<AccountMenu name={session?.me.email ?? ''} detail={session?.me.roles.includes('admin') ? WORDS.admin : undefined} onSignOut={leave} />}
                />
            }
            top={<TopBar trail={trail} />}
            foot={
                <StatusLine>
                    <StatusServer name={WORDS.server.name} state={state} states={{ degraded: { label: WORDS.server.degraded, color: 'warning' } }} />
                    {health.data !== undefined && (
                        <StatusItem label={WORDS.server.database}>{health.data.database ? WORDS.server.databaseUp : WORDS.server.databaseDown}</StatusItem>
                    )}
                    <StatusItem label={WORDS.live.name}>{WORDS.live[live]}</StatusItem>
                    {health.data !== undefined && <StatusItem code>{health.data.version}</StatusItem>}
                </StatusLine>
            }
        >
            <Page>
                {signOutFailed && <Callout tone="critical">{WORDS.signOutFailed}</Callout>}
                {missing ? <NotFound /> : <Notes />}
            </Page>
        </Shell>
    )
}
