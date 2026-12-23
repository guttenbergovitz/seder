/**
 * Native Astro 5+ Content Layer loader for Seder CMS (ADR 0097).
 *
 * Uses Seder's single-snapshot `/api/v1/manifest` endpoint together with
 * `If-None-Match` (`304 Not Modified`), per-record `content_hash` diffing,
 * and outbound `references` invalidation so incremental builds fetch only
 * changed records and remove unpublished entries from Astro's Data Store.
 *
 * Zero runtime dependencies; relies only on standard Web `fetch`.
 */

/** Minimal subset of Astro's Content Layer DataStore used by the loader. */
export interface AstroDataStore {
  get(id: string): unknown;
  set(entry: {
    readonly id: string;
    readonly data: Record<string, unknown>;
    readonly digest?: string;
    readonly rendered?: { readonly html: string };
  }): boolean;
  delete(id: string): void;
  keys(): Iterable<string>;
}

/** Minimal subset of Astro's Content Layer MetaStore persisted between builds. */
export interface AstroMetaStore {
  get(key: string): string | undefined;
  set(key: string, value: string): void;
  delete(key: string): void;
}

/** Minimal subset of Astro's loader logger. */
export interface AstroLoaderLogger {
  info(message: string): void;
  warn(message: string): void;
  error(message: string): void;
}

/** Context supplied by Astro's Content Layer when executing `load`. */
export interface AstroLoaderContext {
  readonly store: AstroDataStore;
  readonly meta: AstroMetaStore;
  readonly logger: AstroLoaderLogger;
}

/** Astro Content Layer loader shape returned by {@link sederLoader}. */
export interface AstroLoader {
  readonly name: string;
  load(context: AstroLoaderContext): Promise<void>;
}

/** Reference entry emitted by `GET /api/v1/manifest`. */
export interface SederManifestReference {
  readonly type: string;
  readonly id: string;
}

/** Single published item emitted by `GET /api/v1/manifest`. */
export interface SederManifestItem {
  readonly id: string;
  readonly type: string;
  readonly slug?: string | null;
  readonly locale?: string | null;
  readonly resolved_locale?: string | null;
  readonly revision: number;
  readonly updated_at: string;
  readonly content_hash: string;
  readonly references: readonly SederManifestReference[];
}

/** Response body returned by `GET /api/v1/manifest`. */
export interface SederManifestDocument {
  readonly schema_version: string;
  readonly items: readonly SederManifestItem[];
}

/** Envelope returned by `GET /api/v1/content/{type}/{id}`. */
export interface SederRecordEnvelope<TData extends Record<string, unknown> = Record<string, unknown>> {
  readonly id: string;
  readonly type: string;
  readonly data: TData;
  readonly revision?: number;
  readonly created_at: string;
  readonly updated_at: string;
  readonly locale?: string;
  readonly resolved_locale?: string;
  readonly _expanded?: Readonly<Record<string, unknown>>;
}

/** Configuration accepted by {@link sederLoader}. */
export interface SederLoaderOptions {
  /** Base URL of the Seder instance (HTTPS, or plain HTTP for localhost/loopback only). */
  readonly url: string;
  /** Content type key declared in `contenttypes.yaml` (for example `'articles'`). */
  readonly type: string;
  /** Optional locale code passed to `/api/v1/manifest` and `/api/v1/content/...`. */
  readonly locale?: string;
  /** Optional comma-separated relation fields passed via `?expand=`. */
  readonly expand?: string;
  /** Optional personal API bearer token (for non-public or draft workflows). */
  readonly token?: string;
  /**
   * When true (default), if any item in the manifest changes or disappears,
   * records referencing it via `references` are also re-fetched.
   */
  readonly includeReferenceChanges?: boolean;
  /** Optional custom `fetch` implementation (useful for unit tests or custom proxies). */
  readonly fetch?: typeof globalThis.fetch;
}

interface PersistedEntryMeta {
  readonly type: string;
  readonly id: string;
  readonly contentHash: string;
  readonly references: readonly SederManifestReference[];
}

interface PersistedSyncMeta {
  readonly version: 1;
  readonly etag: string | null;
  readonly schemaVersion: string;
  readonly entries: Readonly<Record<string, PersistedEntryMeta>>;
}

/** Deterministic incremental sync plan derived from a previous state and a new manifest. */
export interface IncrementalSyncPlan {
  readonly toFetch: readonly SederManifestItem[];
  readonly toDelete: readonly string[];
  readonly unchangedCount: number;
}

const META_KEY = 'seder-sync-v1';

/**
 * Validates that the Seder base URL uses HTTPS (allowing plain HTTP solely for
 * loopback hosts `localhost`, `127.0.0.1`, and `[::1]`) and carries no credentials,
 * query string, or fragment.
 */
export function normaliseBaseUrl(rawUrl: string): string {
  const trimmed = rawUrl.trim().replace(/\/+$/, '');
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    throw new Error(`Invalid Seder URL: ${rawUrl}`);
  }
  if (parsed.username !== '' || parsed.password !== '' || parsed.search !== '' || parsed.hash !== '') {
    throw new Error('Seder URL must not contain credentials, query parameters, or a fragment.');
  }
  const host = parsed.hostname.toLowerCase();
  const isLoopback = host === 'localhost' || host === '127.0.0.1' || host === '[::1]' || host === '::1';
  if (parsed.protocol !== 'https:' && !(parsed.protocol === 'http:' && isLoopback)) {
    throw new Error('Seder URL must use https:// (plain http:// is allowed for localhost only).');
  }
  return trimmed;
}

/** Computes a deterministic store entry ID for a manifest item. */
export function storeEntryId(item: SederManifestItem, fixedLocale?: string): string {
  if (fixedLocale !== undefined) {
    return item.id;
  }
  const loc = item.resolved_locale ?? item.locale;
  return loc !== undefined && loc !== null && loc !== '' ? `${item.id}:${loc}` : item.id;
}

/**
 * Pure planner computing which items must be fetched and which store keys must
 * be deleted, including transitive invalidation across `references`.
 */
export function planIncrementalSync(
  manifest: SederManifestDocument,
  previousEntries: Readonly<Record<string, PersistedEntryMeta>>,
  existingStoreKeys: ReadonlySet<string>,
  targetType: string,
  fixedLocale: string | undefined,
  includeReferenceChanges: boolean,
): IncrementalSyncPlan {
  const targetItems = manifest.items.filter((item) => item.type === targetType);
  const currentKeys = new Set<string>();
  const changedTargets = new Set<string>();
  const directlyDirty = new Set<string>();

  for (const item of manifest.items) {
    const key = storeEntryId(item, fixedLocale);
    if (item.type === targetType) {
      currentKeys.add(key);
    }
    const prev = previousEntries[key];
    const unchanged =
      prev !== undefined &&
      prev.contentHash === item.content_hash &&
      (item.type !== targetType || existingStoreKeys.has(key));
    if (!unchanged) {
      directlyDirty.add(key);
      changedTargets.add(`${item.type}:${item.id}`);
    }
  }

  const toDelete: string[] = [];
  for (const [key, prev] of Object.entries(previousEntries)) {
    if (prev.type === targetType && !currentKeys.has(key)) {
      toDelete.push(key);
      changedTargets.add(`${prev.type}:${prev.id}`);
    }
  }

  const toFetch: SederManifestItem[] = [];
  let unchangedCount = 0;

  for (const item of targetItems) {
    const key = storeEntryId(item, fixedLocale);
    const prev = previousEntries[key];
    const refChanged =
      includeReferenceChanges &&
      changedTargets.size > 0 &&
      (item.references.some((ref) => changedTargets.has(`${ref.type}:${ref.id}`)) ||
        (prev?.references.some((ref) => changedTargets.has(`${ref.type}:${ref.id}`)) ?? false));

    if (directlyDirty.has(key) || refChanged) {
      toFetch.push(item);
    } else {
      unchangedCount += 1;
    }
  }

  return { toFetch, toDelete, unchangedCount };
}

function parsePersistedMeta(raw: string | undefined): PersistedSyncMeta | null {
  if (raw === undefined || raw === '') {
    return null;
  }
  try {
    const parsed: unknown = JSON.parse(raw);
    if (
      typeof parsed === 'object' &&
      parsed !== null &&
      'version' in parsed &&
      parsed.version === 1 &&
      'entries' in parsed &&
      typeof parsed.entries === 'object' &&
      parsed.entries !== null
    ) {
      return parsed as PersistedSyncMeta;
    }
    return null;
  } catch {
    return null;
  }
}

function buildAuthHeaders(token: string | undefined, extra?: Readonly<Record<string, string>>): Headers {
  const headers = new Headers(extra);
  headers.set('Accept', 'application/json');
  if (token !== undefined && token !== '') {
    headers.set('Authorization', `Bearer ${token}`);
  }
  return headers;
}

/**
 * Creates an Astro 5+ Content Layer loader backed by Seder CMS's incremental
 * `/api/v1/manifest` endpoint.
 */
export function sederLoader(options: SederLoaderOptions): AstroLoader {
  const baseUrl = normaliseBaseUrl(options.url);
  const fetchFn = options.fetch ?? globalThis.fetch;
  const includeReferenceChanges = options.includeReferenceChanges ?? true;

  return {
    name: `seder-loader:${options.type}`,

    async load({ store, meta, logger }: AstroLoaderContext): Promise<void> {
      const previous = parsePersistedMeta(meta.get(META_KEY));
      const existingStoreKeys = new Set<string>(store.keys());

      // When reference cascade is enabled, pull the full manifest so changes to
      // referenced components/taxonomies invalidate dependent collection items.
      const manifestParams = new URLSearchParams();
      if (!includeReferenceChanges) {
        manifestParams.set('type', options.type);
      }
      if (options.locale !== undefined && options.locale !== '') {
        manifestParams.set('locale', options.locale);
      }
      const qs = manifestParams.toString();
      const manifestUrl = `${baseUrl}/api/v1/manifest${qs !== '' ? `?${qs}` : ''}`;

      const extraHeaders: Record<string, string> = {};
      if (previous?.etag !== null && previous?.etag !== undefined) {
        const allTrackedPresent = Object.entries(previous.entries)
          .filter(([, entry]) => entry.type === options.type)
          .every(([key]) => existingStoreKeys.has(key));
        if (allTrackedPresent) {
          extraHeaders['If-None-Match'] = previous.etag;
        }
      }

      const manifestResp = await fetchFn(manifestUrl, {
        method: 'GET',
        headers: buildAuthHeaders(options.token, extraHeaders),
      });

      if (manifestResp.status === 304) {
        logger.info(`Seder (${options.type}): manifest unchanged (304 Not Modified; 0 fetched).`);
        return;
      }

      if (!manifestResp.ok) {
        throw new Error(
          `Seder manifest request failed with HTTP ${manifestResp.status} (${manifestUrl}).`,
        );
      }

      const newEtag = manifestResp.headers.get('etag');
      const manifest = (await manifestResp.json()) as SederManifestDocument;

      const plan = planIncrementalSync(
        manifest,
        previous?.entries ?? {},
        existingStoreKeys,
        options.type,
        options.locale,
        includeReferenceChanges,
      );

      for (const removedKey of plan.toDelete) {
        store.delete(removedKey);
      }

      for (const item of plan.toFetch) {
        const recordParams = new URLSearchParams();
        const effectiveLocale = options.locale ?? item.resolved_locale ?? item.locale ?? undefined;
        if (effectiveLocale !== undefined && effectiveLocale !== '') {
          recordParams.set('locale', effectiveLocale);
        }
        if (options.expand !== undefined && options.expand !== '') {
          recordParams.set('expand', options.expand);
        }
        const recordQs = recordParams.toString();
        const recordUrl = `${baseUrl}/api/v1/content/${encodeURIComponent(item.type)}/${encodeURIComponent(item.id)}${recordQs !== '' ? `?${recordQs}` : ''}`;

        const recordResp = await fetchFn(recordUrl, {
          method: 'GET',
          headers: buildAuthHeaders(options.token),
        });
        if (!recordResp.ok) {
          throw new Error(
            `Seder record request failed with HTTP ${recordResp.status} (${recordUrl}).`,
          );
        }
        const envelope = (await recordResp.json()) as SederRecordEnvelope;
        const entryId = storeEntryId(item, options.locale);
        const flattened: Record<string, unknown> = {
          ...envelope.data,
          _seder: {
            id: envelope.id,
            type: envelope.type,
            revision: item.revision,
            content_hash: item.content_hash,
            created_at: envelope.created_at,
            updated_at: envelope.updated_at,
            ...(envelope.locale !== undefined ? { locale: envelope.locale } : {}),
            ...(envelope.resolved_locale !== undefined
              ? { resolved_locale: envelope.resolved_locale }
              : {}),
            ...(envelope._expanded !== undefined ? { expanded: envelope._expanded } : {}),
          },
        };

        store.set({
          id: entryId,
          data: flattened,
          digest: item.content_hash,
        });
      }

      const nextEntries: Record<string, PersistedEntryMeta> = {};
      for (const item of manifest.items) {
        const key = storeEntryId(item, options.locale);
        nextEntries[key] = {
          type: item.type,
          id: item.id,
          contentHash: item.content_hash,
          references: item.references,
        };
      }

      const nextMeta: PersistedSyncMeta = {
        version: 1,
        etag: newEtag,
        schemaVersion: manifest.schema_version,
        entries: nextEntries,
      };
      meta.set(META_KEY, JSON.stringify(nextMeta));

      logger.info(
        `Seder (${options.type}): ${plan.toFetch.length} fetched, ${plan.unchangedCount} unchanged, ${plan.toDelete.length} removed.`,
      );
    },
  };
}
