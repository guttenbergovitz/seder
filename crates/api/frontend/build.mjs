import { build } from 'esbuild';
import { readFileSync } from 'node:fs';

const out = new URL('../src/admin/assets/richtext.js', import.meta.url);
const check = process.argv.includes('--check');
const result = await build({
  entryPoints: ['src/richtext.js'],
  bundle: true,
  minify: true,
  format: 'esm',
  target: 'es2022',
  legalComments: 'none',
  write: !check,
  logLevel: 'warning',
  outfile: out.pathname,
});
if (check) {
  const built = result.outputFiles?.[0]?.text;
  if (built !== readFileSync(out, 'utf8')) {
    console.error('richtext.js is stale; run npm run build');
    process.exit(1);
  }
}
