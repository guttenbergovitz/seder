+++
title = "Media and Murklet image processing"
description = "How Seder stores uploads, enforces content sniffing and visibility, and generates focal-point image variants with embedded Murklet."
weight = 7
+++

Seder handles file uploads and responsive image variants inside the single `seder` binary using an embedded [Murklet](https://github.com/guttenbergovitz/murklet) image-processing engine. No ImageMagick installation, external image proxy, or separate media CDN worker is required.

## Storage and upload verification

Every uploaded file is stored as a record in the built-in `media` collection alongside its binary payload on local disk:

- **Original files** are written under `{MEDIA_PATH}/originals/{id}.{ext}` (defaulting to `./data/media`).
- **Content sniffing:** Seder inspects file magic bytes rather than trusting the client's `Content-Type` header or filename extension. Original client filenames are sanitised (path segments and control characters stripped, capped at 255 characters).
- **Size limit:** uploads are bounded by `MEDIA_MAX_BYTES` (default `20971520` / 20 MiB, hard cap `104857600` / 100 MiB).
- **Dimensions:** raster image pixel dimensions (`width`, `height`) are read from the file header on upload and stored as read-only metadata on the `media` record.

## Publication visibility and URL structure

Media items follow the same draft-and-published lifecycle as every other content type:

| State | Original URL | Derivative URL | Access |
| --- | --- | --- | --- |
| **Published** | `/media/{id}/original.{ext}` | `/media/{id}/{preset}.{ext}` | Public (with `Cache-Control: public, max-age=3600`) |
| **Draft** | `/admin/media/{id}/original` | `/admin/media/{id}/{preset}.{ext}` | Authenticated Admin session only (public `/media/...` returns `404`) |

- **Supported derivative formats:** `.webp`, `.jpg`, `.jpeg`, and `.png`.
- **Raster only:** derivatives are generated for raster images (JPEG, PNG, WebP, GIF, AVIF). Non-raster uploads such as SVG and PDF are served as originals only; requesting a derivative preset for an SVG or PDF returns `404`.

## Built-in Murklet presets

When `MEDIA_PRESETS` is unset, Seder configures three default presets in embedded Murklet:

| Preset | Dimensions | Fit mode | Quality | Typical use |
| --- | --- | --- | --- | --- |
| `thumb` | `320 × 320` | `cover` | `80` | Square thumbnails, avatars, and library previews |
| `card` | `800 × 600` | `cover` | `80` | Article cards and social/list previews |
| `large` | `1600` wide (auto height) | `scale-down` | `82` | Full-width hero and editorial body images |

### Focal-point cropping

Each image record stores optional normalised coordinates `focal_x` and `focal_y` (`0.0` to `1.0`), set visually in **Admin → Library → Media**. When Murklet renders a `cover` preset such as `thumb` or `card`, it crops around `(focal_x, focal_y)` so portraits and key subjects remain framed across aspect ratios.

## Custom presets (`MEDIA_PRESETS`)

To replace the built-in presets with your own responsive breakpoints, set `MEDIA_PRESETS` to a TOML file containing `[presets.<name>]` tables. Murklet validates the file on startup.

```toml
# media-presets.toml
[presets.thumb]
width = 320
height = 320
fit = "cover"
quality = 80

[presets.hero_desktop]
width = 1920
height = 960
fit = "cover"
quality = 82

[presets.hero_mobile]
width = 768
height = 512
fit = "cover"
quality = 80

[presets.article_body]
width = 1200
fit = "scale-down"
quality = 82
```

```sh
MEDIA_PRESETS=./media-presets.toml seder
```

{% notice() %}
Murklet caches rendered derivatives on disk under `MEDIA_PATH` and serves them with HTTP cache headers, so each `(id, preset, format)` combination is processed once and reused across requests.
{% end %}

## Consuming media in REST and GraphQL

When a record references a `media` item via an `image` or `file` field, resolved API payloads return a structured asset object containing the original URL, metadata, focal point, and a `variants` map pointing to the `.webp` URL of every configured preset:

```json
{
  "id": "0194f1c2-...",
  "url": "/media/0194f1c2-.../original.jpg",
  "mime": "image/jpeg",
  "title": "Workshop desk",
  "alt": "Timber desk with notebooks and morning light",
  "filename": "workshop-desk.jpg",
  "width": 2400,
  "height": 1600,
  "focal_x": 0.42,
  "focal_y": 0.35,
  "variants": {
    "thumb": "/media/0194f1c2-.../thumb.webp",
    "card": "/media/0194f1c2-.../card.webp",
    "large": "/media/0194f1c2-.../large.webp"
  }
}
```

Frontends that need a fallback format (for example JPEG for email clients or Open Graph tags) can swap `.webp` for `.jpg` or `.png` on any preset URL (for example `/media/{id}/card.jpg`).
