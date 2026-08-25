import vue from '@vitejs/plugin-vue'
import { defineConfig } from 'vitest/config'

export default defineConfig({
  // Single-file components are compiled by the official plugin; without it vitest
  // hands vitest-transformed `.vue` text straight to node and every import throws.
  plugins: [vue()],
  test: {
    globals: true,
    environment: 'happy-dom',
    include: ['packages/*/tests/**/*.spec.ts'],
    coverage: {
      provider: 'v8',
      include: ['packages/*/src/**/*.{ts,vue}'],
      exclude: [
        // The generated contract is not hand-written code and has no branches to cover.
        'packages/*/src/api/generated/**',
        // The gallery is an application shell whose only behaviour is mounting the
        // library's components. It is covered by the Playwright suite that drives it
        // in a real browser, which is the only place its behaviour is observable.
        'packages/preview/**',
      ],
      thresholds: { lines: 100, branches: 100, functions: 100, statements: 100 },
    },
  },
})
