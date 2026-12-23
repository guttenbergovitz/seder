import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const frontendDir = dirname(fileURLToPath(import.meta.url));
const repoRoot = resolve(frontendDir, '../../..');
const tscBin = join(frontendDir, 'node_modules', '.bin', process.platform === 'win32' ? 'tsc.cmd' : 'tsc');
const tmpDir = mkdtempSync(join(tmpdir(), 'seder-codegen-ts-'));

try {
  const generatedPath = join(tmpDir, 'seder-types.ts');
  const consumerPath = join(tmpDir, 'consumer.ts');

  execFileSync(
    'cargo',
    [
      'run',
      '--quiet',
      '--locked',
      '--bin',
      'seder',
      '--',
      'codegen',
      'ts',
      '--schema',
      join(repoRoot, 'contenttypes.yaml'),
      '--out',
      generatedPath,
      '--force',
    ],
    { cwd: repoRoot, stdio: 'inherit' },
  );

  const generated = readFileSync(generatedPath, 'utf8');
  if (/\b:\s*any\b|\bany\[\]/.test(generated)) {
    throw new Error('Generated TypeScript contains forbidden `any` type.');
  }

  writeFileSync(
    consumerPath,
    `import type {
  SederContentMap,
  SederListResponse,
  SederRecord,
  SederRichTextDoc,
} from './seder-types.js';

export type AnyTypeKey = keyof SederContentMap;

export function countItems<K extends AnyTypeKey>(
  page: SederListResponse<SederContentMap[K]>,
): number {
  const nextFlag: boolean = page.meta.has_next ?? false;
  return nextFlag ? page.items.length : page.meta.count;
}

export function extractId<TData>(record: SederRecord<TData>): string {
  return record.id;
}

export const emptyDoc: SederRichTextDoc = {
  type: 'doc',
  content: [],
};
`,
    'utf8',
  );

  execFileSync(
    tscBin,
    [
      '--noEmit',
      '--strict',
      '--exactOptionalPropertyTypes',
      '--noUncheckedIndexedAccess',
      '--target',
      'ES2022',
      '--module',
      'ESNext',
      '--moduleResolution',
      'bundler',
      generatedPath,
      consumerPath,
    ],
    { cwd: tmpDir, stdio: 'inherit' },
  );

  console.log('Generated TypeScript compiled cleanly with tsc --strict --exactOptionalPropertyTypes.');
} finally {
  rmSync(tmpDir, { recursive: true, force: true });
}
