import vue from '@vitejs/plugin-vue'
import { defineConfig } from 'vite'

/**
 * Where a live gallery finds forge's queue API.
 *
 * The router mounts its routes at the root — `/health`, `/queue/overview` — so the
 * prefix is stripped on the way through. Override the target when `jobs-server` is
 * somewhere other than its default port.
 */
const JOBS_API_PROXY = {
  '/jobs-api': {
    target: process.env.FORGE_JOBS_API ?? 'http://127.0.0.1:8787',
    changeOrigin: true,
    rewrite: (path: string) => path.replace(/^\/jobs-api/, ''),
  },
}

export default defineConfig({
  plugins: [vue()],
  /**
   * Served under `/forge/`, not `/`.
   *
   * agendia reviews this gallery by proxying `/forge` from its own dev server, and a
   * proxy that rewrites the path away still hands back HTML linking `/assets/…` —
   * which the *console's* server then tries to serve, and does not have. Emitting the
   * base into the asset URLs is what makes the same bundle work at both origins.
   */
  base: '/forge/',
  /**
   * Every unknown path serves `index.html`.
   *
   * The tab lives in the path — `/forge/queues` — so a refresh asks the server for a file that does
   * not exist. Without the fallback that is a 404 rather than the tab the reader was on, which is
   * the whole point of putting it in the path.
   */
  appType: 'spa',
  // Loopback only. This is a gallery of a library's components, not something that
  // wants to be reachable from the LAN of whoever is running it.
  //
  // `/jobs-api` is proxied on both servers so the live mode works when the gallery is
  // opened here directly, not only when a host app proxies it. Same prefix either way,
  // so one build serves both: the panel asks its own origin and whichever server
  // answered forwards it.
  server: { host: '127.0.0.1', port: 5180, strictPort: true, proxy: JOBS_API_PROXY },
  preview: { host: '127.0.0.1', port: 5180, strictPort: true, proxy: JOBS_API_PROXY },
})
