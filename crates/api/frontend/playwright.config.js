import { fileURLToPath } from 'node:url';
import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { defineConfig } from '@playwright/test';

const host = '127.0.0.1';
const port = '39334';
const baseURL = `http://${host}:${port}`;

export default defineConfig({
  testDir: './tests',
  workers: 1,
  forbidOnly: Boolean(process.env.CI),
  use: {
    baseURL,
    browserName: 'chromium',
  },
  webServer: {
    command: 'cargo run --locked -p api',
    cwd: fileURLToPath(new URL('../../../', import.meta.url)),
    url: `${baseURL}/health`,
    reuseExistingServer: false,
    timeout: 300_000,
    env: {
      HOST: host,
      PORT: port,
      DATABASE_URL: ':memory:',
      MEDIA_PATH: mkdtempSync(join(tmpdir(), 'seder-media-')),
      SCHEMA_PATH: fileURLToPath(new URL('./tests/contenttypes.yaml', import.meta.url)),
      TEMPLATE_PATH: fileURLToPath(new URL('../../../themes/default/templates/record.html', import.meta.url)),
      ADMIN_USERNAME: 'editor',
      ADMIN_PASSWORD: 'local-browser-test',
      COOKIE_SECURE: '0',
      ENABLE_COMPONENT_CATALOGUE: '1',
      GRAPHQL_ADMIN_TOKEN: 'local-browser-graphql',
    },
  },
});
