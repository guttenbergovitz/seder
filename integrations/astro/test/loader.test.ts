import assert from 'node:assert/strict';
import test from 'node:test';
import {
  normaliseBaseUrl,
  sederLoader,
  type AstroDataStore,
  type AstroLoaderLogger,
  type AstroMetaStore,
  type SederManifestDocument,
} from '../src/index.ts';

function createMemoryContext(): {
  readonly store: AstroDataStore;
  readonly meta: AstroMetaStore;
  readonly logger: AstroLoaderLogger;
  readonly records: Map<string, Record<string, unknown>>;
  readonly logs: string[];
} {
  const records = new Map<string, Record<string, unknown>>();
  const metaMap = new Map<string, string>();
  const logs: string[] = [];

  const store: AstroDataStore = {
    get: (id) => records.get(id),
    set: (entry) => {
      records.set(entry.id, entry.data);
      return true;
    },
    delete: (id) => {
      records.delete(id);
    },
    keys: () => records.keys(),
  };
  const meta: AstroMetaStore = {
    get: (key) => metaMap.get(key),
    set: (key, value) => {
      metaMap.set(key, value);
    },
    delete: (key) => {
      metaMap.delete(key);
    },
  };
  const logger: AstroLoaderLogger = {
    info: (msg) => logs.push(msg),
    warn: (msg) => logs.push(msg),
    error: (msg) => logs.push(msg),
  };
  return { store, meta, logger, records, logs };
}

test('normaliseBaseUrl allows HTTPS and loopback HTTP, rejects insecure remote URLs', () => {
  assert.equal(normaliseBaseUrl('https://cms.example.org/'), 'https://cms.example.org');
  assert.equal(normaliseBaseUrl('http://localhost:3000'), 'http://localhost:3000');
  assert.equal(normaliseBaseUrl('http://127.0.0.1:3000'), 'http://127.0.0.1:3000');
  assert.equal(normaliseBaseUrl('http://[::1]:3000'), 'http://[::1]:3000');
  assert.throws(() => normaliseBaseUrl('http://cms.example.org'));
  assert.throws(() => normaliseBaseUrl('https://user:pass@cms.example.org'));
  assert.throws(() => normaliseBaseUrl('https://cms.example.org?x=1'));
});

test('sederLoader performs initial sync, 304 short-circuit, reference invalidation, and stale deletion', async () => {
  let currentEtag = '"manifest-v1"';
  let currentManifest: SederManifestDocument = {
    schema_version: 'sha256:schema-1',
    items: [
      {
        id: 'banner-1',
        type: 'banners',
        revision: 1,
        updated_at: '2026-12-24T00:00:00Z',
        content_hash: 'sha256:banner-v1',
        references: [],
      },
      {
        id: 'art-1',
        type: 'articles',
        slug: 'first',
        revision: 1,
        updated_at: '2026-12-24T00:00:00Z',
        content_hash: 'sha256:art1-v1',
        references: [{ type: 'banners', id: 'banner-1' }],
      },
      {
        id: 'art-2',
        type: 'articles',
        slug: 'second',
        revision: 1,
        updated_at: '2026-12-24T00:00:00Z',
        content_hash: 'sha256:art2-v1',
        references: [],
      },
    ],
  };

  let bannerHeadline = 'Spring Sale';
  const fetchedUrls: string[] = [];

  const mockFetch: typeof globalThis.fetch = async (input, init) => {
    const url = typeof input === 'string' ? input : input.toString();
    fetchedUrls.push(url);
    const headers = new Headers(init?.headers);

    if (url.startsWith('https://cms.example.org/api/v1/manifest')) {
      if (headers.get('if-none-match') === currentEtag) {
        return new Response(null, { status: 304, headers: { etag: currentEtag } });
      }
      return new Response(JSON.stringify(currentManifest), {
        status: 200,
        headers: { 'content-type': 'application/json', etag: currentEtag },
      });
    }

    if (url.includes('/api/v1/content/articles/art-1')) {
      return new Response(
        JSON.stringify({
          id: 'art-1',
          type: 'articles',
          data: { title: 'First Post', banner_headline: bannerHeadline },
          created_at: '2026-12-24T00:00:00Z',
          updated_at: '2026-12-24T00:00:00Z',
        }),
        { status: 200, headers: { 'content-type': 'application/json' } },
      );
    }

    if (url.includes('/api/v1/content/articles/art-2')) {
      return new Response(
        JSON.stringify({
          id: 'art-2',
          type: 'articles',
          data: { title: 'Second Post' },
          created_at: '2026-12-24T00:00:00Z',
          updated_at: '2026-12-24T00:00:00Z',
        }),
        { status: 200, headers: { 'content-type': 'application/json' } },
      );
    }

    return new Response('not found', { status: 404 });
  };

  const ctx = createMemoryContext();
  const loader = sederLoader({
    url: 'https://cms.example.org',
    type: 'articles',
    expand: 'banner',
    fetch: mockFetch,
  });

  // 1. Initial sync fetches manifest + 2 articles (banners belong to another type).
  await loader.load(ctx);
  assert.equal(ctx.records.size, 2);
  assert.equal(ctx.records.get('art-1')?.['title'], 'First Post');
  assert.equal(ctx.records.get('art-1')?.['banner_headline'], 'Spring Sale');
  assert.equal(fetchedUrls.length, 3);

  // 2. Second sync with identical ETag receives 304 and fetches 0 records.
  fetchedUrls.length = 0;
  await loader.load(ctx);
  assert.equal(fetchedUrls.length, 1);
  assert.equal(ctx.records.size, 2);

  // 3. Banner changes + art-2 is unpublished. art-1's own content_hash stays
  // unchanged, yet it must be re-fetched because it references banner-1.
  currentEtag = '"manifest-v2"';
  bannerHeadline = 'Autumn Edition';
  currentManifest = {
    schema_version: 'sha256:schema-1',
    items: [
      {
        id: 'banner-1',
        type: 'banners',
        revision: 2,
        updated_at: '2026-12-24T01:00:00Z',
        content_hash: 'sha256:banner-v2',
        references: [],
      },
      {
        id: 'art-1',
        type: 'articles',
        slug: 'first',
        revision: 1,
        updated_at: '2026-12-24T00:00:00Z',
        content_hash: 'sha256:art1-v1',
        references: [{ type: 'banners', id: 'banner-1' }],
      },
    ],
  };

  fetchedUrls.length = 0;
  await loader.load(ctx);
  assert.equal(ctx.records.size, 1);
  assert.equal(ctx.records.has('art-2'), false);
  assert.equal(ctx.records.get('art-1')?.['banner_headline'], 'Autumn Edition');
  assert.equal(fetchedUrls.length, 2, 'manifest + cascaded art-1 only');
});
