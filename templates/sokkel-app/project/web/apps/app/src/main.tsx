import './app.css'

import { loadSokkelWords, LOCALE, type Messages, onAccountChange } from '@app-name/api'
import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { ErrorBoundary } from '@winterop-com/sokkel-ui/ErrorBoundary'
import { LocaleProvider } from '@winterop-com/sokkel-ui/LocaleProvider'
import { TooltipProvider } from '@winterop-com/sokkel-ui/primitives/tooltip'
import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { HashRouter } from 'react-router'

import { App } from './App'

const queries = new QueryClient({
    defaultOptions: { queries: { retry: 1, refetchOnWindowFocus: true } },
})
// What one account fetched is never shown to the next one signed in on this page.
onAccountChange(() => queries.clear())

const root = document.getElementById('root')
if (root === null) throw new Error('No #root element in index.html')

// The library's parts speak the chosen language, so its words come first; a failure renders in English.
void loadSokkelWords()
    .catch((): Messages | undefined => undefined)
    .then((messages) => {
        createRoot(root).render(
            <StrictMode>
                <LocaleProvider locale={LOCALE} messages={messages}>
                    <ErrorBoundary inset>
                        <QueryClientProvider client={queries}>
                            <HashRouter>
                                <TooltipProvider>
                                    <App />
                                </TooltipProvider>
                            </HashRouter>
                        </QueryClientProvider>
                    </ErrorBoundary>
                </LocaleProvider>
            </StrictMode>,
        )
    })
