# ADR 0074: Location field with Photon geocoding and keyless map embeds

- **Status:** Accepted
- **Date:** 2026-12-15

## Context

Editors frequently need to attach a physical location to an event, venue, or
article: geographic coordinates, an optional human-readable address and place
label, and a map link. Relying on a paid Google Maps or Apple MapKit JS API
key would break Seder's zero-key self-hosted default, while loading third-party
map iframes on initial page render leaks visitor IP addresses without consent.

## Decision

### 1. Stored value contract (`type: location`)

A `location` field stores a validated JSON object at its declared field path
(and may declare `localized: true` in `fields` mode):

```json
{
  "lat": 54.352,
  "lng": 18.6466,
  "label": "Gdańsk Main Town Hall",
  "address": "Długa 46, 80-831 Gdańsk, Poland",
  "map_url": "https://www.openstreetmap.org/?mlat=54.352&mlon=18.6466#map=15/54.352/18.6466"
}
```

- `lat` (`-90.0..=90.0`, finite) and `lng` (`-180.0..=180.0`, finite) are
  required whenever the field is non-null.
- `label` (optional string, max 200 characters) and `address` (optional string,
  max 500 characters) are plain text.
- `map_url` (optional string, max 2048 characters) must be an `https://` link
  from OpenStreetMap, Google Maps, or Apple Maps.
- Unknown keys are rejected.

### 2. Geocoding via Photon (keyless, configurable, cached)

- The admin exposes an authenticated `GET /admin/location-geocode` endpoint
  supporting forward geocoding (`?q=<query>`) and reverse geocoding
  (`?lat=<lat>&lng=<lng>`).
- Lookups query Photon (`PHOTON_URL`, defaulting to `https://photon.komoot.io`)
  over HTTPS with a polite User-Agent and no API key.
- Results are cached in a bounded in-memory TTL cache (15 minutes, max 500
  entries) to honour Photon's fair-use limits and avoid redundant requests.

### 3. Privacy-first map rendering

- OpenStreetMap is the keyless default map target derived directly from
  `(lat, lng)` when `map_url` is omitted.
- Both REST/GraphQL consumers and the MiniJinja `location` filter receive
  structured coordinates and canonical links without embedding third-party
  tracking scripts or auto-loading iframes; the template filter renders an
  accessible escaped link/card opening the map only on visitor click.

## Consequences

- Self-hosted installations get geocoding and maps out of the box with zero
  API keys and no external JavaScript on public pages.
- Operators can point `PHOTON_URL` at a self-hosted Photon instance for high
  editorial volume or air-gapped environments.
- Headless frontends remain free to render interactive maps (Leaflet,
  MapLibre, Google Maps, or Apple MapKit JS) from the validated `lat`/`lng`
  payload.
