import js from '@eslint/js'
import eslintPluginVue from 'eslint-plugin-vue'
import globals from 'globals'
import tseslint from 'typescript-eslint'

/**
 * Lint policy for the JS workspace — the counterpart of `[workspace.lints]` in
 * `Cargo.toml`, so both halves of the repo are held to a stated standard rather
 * than to whatever the author happened to write.
 *
 * `vue-tsc` already runs in strict mode with `noUnusedLocals` and
 * `noUncheckedIndexedAccess`, so this is deliberately *not* a second type checker.
 * It covers what types cannot: template correctness in single-file components,
 * accidental `any` leaking into a published signature, and the floating promises
 * that a polling panel is exactly the place to find.
 */
export default tseslint.config(
  {
    // Build output, dependencies, and coverage reports are not source.
    //
    // `src/api/generated` is excluded for the same reason it is excluded from the
    // coverage thresholds: it is emitted by `scripts/generate-ts.sh` from the Rust,
    // and a lint finding there is a finding against the generator, which no edit to
    // the output can fix — the next `--check` run would revert it anyway.
    ignores: [
      '**/dist/**',
      '**/node_modules/**',
      'coverage/**',
      'target/**',
      'test-results/**',
      'playwright-report/**',
      'packages/*/src/api/generated/**',
    ],
  },

  js.configs.recommended,
  tseslint.configs.recommended,
  // `essential`, not `recommended`: the higher tiers are largely a formatter —
  // attribute-per-line, tag line breaks, self-closing style. This repo formats its
  // templates deliberately and runs no prettier, so adopting those would mean 300
  // warnings about existing, intentional layout. `essential` is the error-prevention
  // tier: `v-for` without `:key`, duplicate attributes, a `v-if` that shadows it.
  eslintPluginVue.configs['flat/essential'],

  {
    files: ['**/*.{ts,vue}'],
    languageOptions: {
      globals: { ...globals.browser },
      parserOptions: {
        // The Vue plugin parses `.vue` with `vue-eslint-parser`; the TypeScript in a
        // `<script setup lang="ts">` block still needs the TS parser handed to it, or
        // every type annotation reads as a syntax error.
        parser: tseslint.parser,
        ecmaVersion: 'latest',
        sourceType: 'module',
      },
    },
    rules: {
      // An unused name is either a leftover or a mistake. The leading-underscore
      // escape hatch is kept for the deliberate ones — a positional callback
      // parameter that exists only so the next one lines up.
      '@typescript-eslint/no-unused-vars': [
        'error',
        { argsIgnorePattern: '^_', varsIgnorePattern: '^_', caughtErrorsIgnorePattern: '^_' },
      ],
      // These packages publish their own `.d.ts` by publishing their source. An `any`
      // in a signature here becomes an `any` in a consumer's editor.
      '@typescript-eslint/no-explicit-any': 'error',
      // `shallowOnly`, because half this library's API is a handle the consumer hands
      // in to be written through. `sharedIndex()` returns a `{ value }` a chart *must*
      // assign to for two charts to share one crosshair — the default rule reads that
      // as a mutated prop and would have the component emit an event back to a parent
      // that only forwards it to the object the child already holds. Assigning to the
      // prop binding itself, `props.crosshair = x`, is still an error.
      'vue/no-mutating-props': ['error', { shallowOnly: true }],
    },
  },

  {
    // Config files and the Playwright suite run in node, not a browser.
    files: ['*.config.{ts,js}', 'e2e/**/*.ts', 'packages/*/*.config.ts'],
    languageOptions: { globals: { ...globals.node } },
  },
)
