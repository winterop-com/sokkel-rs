import tailwindcss from '@tailwindcss/vite'
import react from '@vitejs/plugin-react'
import { appearanceScript } from '@winterop-com/sokkel-ui/lib/appearance'
import { sokkelStyles } from '@winterop-com/sokkel-ui/vite'
import { defineConfig } from 'vite'

/** Wears the kept look on <html> before the page draws, so it never opens in the wrong scheme. */
const appearance = {
    name: 'appearance',
    transformIndexHtml: () => [{ tag: 'script', children: appearanceScript(), injectTo: 'head-prepend' as const }],
}

/**
 * The server the dev server hands `/api` to, the live feed's WebSocket included; its paths keep the
 * prefix. `Host` stays as the browser sent it (no `changeOrigin`): the server opens a feed with the
 * session's cookie only when the handshake's `Origin` names its `Host`.
 */
const server = process.env.APP_NAME_API ?? 'http://127.0.0.1:8080'

/** Relative asset paths, so the build also loads from a file inside a phone shell. */
export default defineConfig({
    base: './',
    plugins: [react(), sokkelStyles(), tailwindcss(), appearance],
    server: {
        port: Number(process.env.APP_NAME_WEB_PORT ?? 5173),
        strictPort: true,
        proxy: { '/api': { target: server, changeOrigin: false, ws: true } },
    },
})
