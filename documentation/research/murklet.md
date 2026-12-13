# Findings: Murklet as the image delivery engine

Scope: whether [Murklet](https://github.com/guttenbergovitz/murklet), an
image proxy maintained alongside Seder, can provide the derivative
generation and delivery planned in [ADR 0012](../adr/0012-media.md) and
[ADR 0015](../adr/0015-derivative-concurrency.md). Reviewed against Murklet
0.9.7 (`develop`, December 2026).

## What Murklet provides

- Named presets (`[presets.<name>]`) and per-origin policies, including
  `presets_only`, allowed formats and a maximum target dimension.
- Focal-point cropping as `gravity=fp:<x>:<y>` in the 0–1 range, matching
  the focal point that ADR 0012 stores on the media record.
- Local filesystem and S3-compatible origins with path-traversal and SSRF
  defences.
- Request coalescing for transforms and source fetches, bounded transform
  and fetch concurrency, a pending-work limit, streaming byte budgets and
  `503` with `Retry-After` under pressure. These cover the per-process half
  of ADR 0015.
- A filesystem variant cache with TTL and disk-budget eviction, strong
  ETags, `304` responses and per-source purge in constant time.
- Optional HMAC request signing and Prometheus metrics.

Murklet states that it is not a digital asset manager. Upload, metadata,
alt text and reference integrity stay with the host application.

## Library readiness

Murklet is a single crate with `src/lib.rs` and a thin binary (its ADR
0002). Every module is public. The host-facing pieces exist:

- `MurkletConfig::from_toml_str` and `from_file`;
- `MurkletConfig::preset_registry` to inspect preset names;
- `http::build_router(Arc<AppState>) -> axum::Router` with `/load`,
  `/healthz`, `/metrics` and the purge routes;
- `application::purge_source_entries` for one source.

Gaps for an embedding host:

- `AppState` is assembled in `src/main.rs` from the configuration, origins,
  caches, watermarks and limits. A host would have to copy that wiring.
- The public surface is every module, so internal refactoring can break a
  host. There is no curated, documented embedding API.
- Every dependency is unconditional: the CLI logging stack, `reqwest` for
  the HTTP origin, the S3 signer, metrics and the AVIF encoder (`rav1e`,
  slow to compile). A host that only needs local files and WebP pays for
  all of them.
- `publish = false`; hosts can depend on a git tag, and tags `v0.9.x`
  exist.

Seder and Murklet both use `axum 0.8` and Tokio. Murklet requires Rust
1.88; Seder pins 1.100.1.

## Options compared

| | Embedded library | Separate service |
| --- | --- | --- |
| Processes | One | Two, sharing storage |
| Stable `/media/{id}/{preset}.{ext}` URLs | Seder handles the route and calls Murklet | Needs a redirect or proxy in Seder, or Murklet path routes (planned) |
| Public URL signing | Not needed; Seder builds the request | Needed or `presets_only` |
| Fault isolation | Murklet's pre-allocation limits only | Full process isolation |
| Build cost | Image stack compiles into Seder | Seder stays small |
| Murklet changes needed | Embedding API and feature flags | None |

## Result

Embedding fits Seder's lightweight, self-hosted goal and keeps the stable
URL contract of ADR 0012. A separate Murklet remains possible later as a
configuration option for deployments that want process isolation. The
decision is recorded in
[ADR 0048](../adr/0048-image-delivery-through-embedded-murklet.md). The
embedding API is proposed in Murklet's own ADR 0005.
