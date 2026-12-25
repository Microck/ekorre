import cloudflare from '@cloudflare/oxlint-config';
import { defineConfig } from 'oxlint';

export default defineConfig({
  extends: [cloudflare],
  env: cloudflare.env,
  plugins: [...(cloudflare.plugins ?? []), 'react', 'nextjs'],
  ignorePatterns: [...cloudflare.ignorePatterns, '.next', '.source', 'next-env.d.ts'],
  rules: { 'eslint/complexity': 'error' },
});
