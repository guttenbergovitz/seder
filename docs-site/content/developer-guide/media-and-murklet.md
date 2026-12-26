+++
title = "Media and Murklet image processing"
description = "How Seder stores uploads, applies non-destructive crop boxes and focal points, and generates LQIP, greyscale, and responsive image variants with embedded Murklet."
weight = 7
+++

Seder handles file uploads and responsive image variants inside the single `seder` binary using an embedded [Murklet](https://github.com/guttenbergovitz/murklet) image-processing engine. No ImageMagick installation, external image proxy, or separate media CDN worker is required.

## Storage and upload verification

Every uploaded file is stored as a record in the built-in `media` collection alongside its binary payload on local disk:

- **Original files** are written under `{MEDIA_PATH}/originals/{id}.{ext}` (defaulting to `./data/media`). A [replacement file](@/user-guide/media-library.md#replacing-a-file) is written beside it as `{id}-{sha256}.{ext}`, so earlier revisions keep their file until the record is permanently deleted.
- **Checksum:** an original is served only while its content matches the SHA-256 recorded on the record. A file changed outside Seder is not served.
- **Content sniffing:** Seder inspects file magic bytes rather than trusting the client's `Content-Type` header or filename extension. Original client filenames are sanitised (path segments and control characters stripped, capped at 255 characters).
- **Size limit:** uploads are bounded by `MEDIA_MAX_BYTES` (default `20971520` / 20 MiB, hard cap `104857600` / 100 MiB).
- **Folders:** an optional logical `folder` on the record groups uploads. It is metadata only; the file is stored by ID.

## Accepted formats

Seder decides the format from the file's content. The name and the declared type are
ignored.

| Format | Recognised by | MIME type |
| --- | --- | --- |
| JPEG, PNG, GIF, WebP, AVIF | Magic bytes | `image/*` |
| SVG | UTF-8 text whose first element is `<svg>` | `image/svg+xml` |
| PDF | `%PDF-` prefix | `application/pdf` |
| DOCX, XLSX, PPTX | ZIP package whose main part and content type match | Office OOXML types |
| CSV | UTF-8 text with at least two lines and the same comma or semicolon count on each | `text/csv` |
| TXT | UTF-8 text without control characters other than tab, newline and carriage return | `text/plain` |

Refused: empty files, markup that starts with `<` (apart from SVG), legacy `DOC`, `XLS` and
`PPT`, and Office packages that contain a macro project (`vbaProject.bin`, in any letter case),
a macro-enabled content type (in any letter case), embedded OLE or ActiveX objects (`embeddings/`, `activeX/`), external `.rels` targets other than plain web hyperlinks (`attachedTemplate`, `externalLink`, `oleObject`, external images), or duplicate entry names.

Office packages are checked from their ZIP central directory, `[Content_Types].xml`, and `.rels`
parts only — Seder never extracts the package. Limits on what a package may declare:

- at most 10 000 entries;
- at most 200 MiB of declared uncompressed data;
- a compression ratio of at most 100:1 for each entry;
- no encrypted entries;
- no XML DTD or entity declarations in `[Content_Types].xml` or `.rels`.

These limits are fixed. They are a best estimate, not a measured threshold.

## Delivery

- **Streaming & caching:** original files are streamed directly from disk in 64 KiB chunks rather than buffered in memory. Responses include strong `ETag` (SHA-256 content hash), `Accept-Ranges: bytes`, `304 Not Modified` on matching `If-None-Match` (without opening the file), and single-range `206 Partial Content` / `416 Range Not Satisfiable` support.
- **Single-flight crops & cache cap:** concurrent derivative requests sharing a master crop decode the source image once behind a per-key single-flight lock, and a periodic background sweep bounds `originals/_crops/` to `MEDIA_CROP_CACHE_MAX_BYTES` (default 256 MiB).
- **Images** (including SVG) are served inline. SVG also carries a `sandbox` policy.
- **Everything else** is served as an attachment, with `sandbox` and `nosniff`, so that
  a browser downloads it and never renders it inside Seder's origin.

## Malware scanning

Set `MEDIA_SCAN=clamd://host:port` to scan every upload with a ClamAV daemon. Seder sends
the file over the `INSTREAM` command and stores it only if the daemon reports it clean.

- An infected file is refused. The scanner's signature name is not shown to editors.
- If the daemon cannot be reached, or answers with anything other than a clean or
  infected verdict, the upload is refused. Nothing is stored, so the upload can be retried.
- Files larger than the daemon's own `StreamMaxLength` are refused by the daemon. Keep
  `MEDIA_MAX_BYTES` within that limit.

Scanning is synchronous: the verdict comes back with the upload. Scans do not run again
later, so update the daemon's signatures on its own schedule.

## Public origin for documents

Set `MEDIA_PUBLIC_URL` to give published documents a separate origin, for example
`https://files.example.org`. Their public links then point there, so a parser flaw in a
document cannot run in the site's own origin. Images keep relative links.

Seder does not provision the second origin. Point a second host name at the same instance,
or at a reverse proxy in front of it, and make sure `/media/…` answers on that host. The
admin interface still shows the path on this server.

- **Dimensions:** raster image pixel dimensions (`width`, `height`) are read from the file header on upload and stored as read-only metadata on the `media` record. A raster whose header cannot be read is refused at upload. One budget applies everywhere: at most 50 megapixels, checked at upload, before a crop is decoded, and as Murklet's `max_decoded_pixels`.

## Publication visibility and URL structure

Media items follow the same draft-and-published lifecycle as every other content type:

| State | Original URL | Derivative URL | Access |
| --- | --- | --- | --- |
| **Published** | `/media/{id}/original.{ext}` | `/media/{id}/{preset}.{ext}` | Public (with `Cache-Control: public, max-age=3600`) |
| **Draft** | `/admin/media/{id}/original` | `/admin/media/{id}/{preset}.{ext}` | Authenticated Admin session only (public `/media/...` returns `404`) |

- **Supported derivative formats:** `.webp`, `.jpg`, `.jpeg`, and `.png`.
- **Raster only:** derivatives are generated for raster images (JPEG, PNG, WebP, GIF, AVIF). Non-raster uploads such as SVG and PDF are served as originals only; requesting a derivative preset for an SVG or PDF returns `404`.
- **Preset-only security boundary:** Seder never accepts arbitrary dimensions or effects in URL query parameters. Every derivative must match a named preset configured at startup, protecting the server from cache-exhaustion attacks.

## Built-in Murklet presets

When `MEDIA_PRESETS` is unset, Seder configures four default presets in embedded Murklet:

| Preset | Dimensions | Fit mode | Quality & effects | Typical use |
| --- | --- | --- | --- | --- |
| `thumb` | `320 × 320` | `cover` | `quality = 80` | Square thumbnails, avatars, and library previews |
| `card` | `800 × 600` | `cover` | `quality = 80` | Article cards and social/list previews |
| `large` | `1600` wide (auto height) | `scale-down` | `quality = 82` | Full-width hero and editorial body images |
| `lqip` | `32` wide (auto height) | `scale-down` | `quality = 40`, `blur = "4.0"` | Blurred low-quality placeholder for smooth blur-in image loading |

## Non-destructive crop box and focal point

Every image record in the `media` collection supports two composable framing controls without ever mutating the stored original:

- **Focal point (`focal_x`, `focal_y` in `0.0..=1.0`):** marks the subject of the photograph. Murklet passes this point as `gravity=fp:x:y` when rendering `cover` presets (`thumb`, `card`, or custom aspect-ratio presets).
- **Master crop box (`crop_x`, `crop_y`, `crop_w`, `crop_h` in `0.0..=1.0`):** defines a non-destructive rectangular cut of the original image (for example removing a distracting edge or screenshot chrome). When set, Seder crops the original once into a cached source under `{MEDIA_PATH}/originals/_crops/`, remaps `(focal_x, focal_y)` into the cropped coordinate space, and feeds the result to Murklet for every preset — including `lqip`, `thumb`, `card`, and `large`.

Clearing the crop fields (or clicking **Reset crop** in Admin) restores the full original frame immediately.

## Custom presets and effects (`MEDIA_PRESETS`)

To replace the built-in presets with your own responsive breakpoints or editorial effects (such as greyscale portraits, Retina `dpr`, or custom blur placeholders), set `MEDIA_PRESETS` to a TOML file containing `[presets.<name>]` tables. Murklet validates every option on startup.

### Supported preset options

| Option | Values | Description |
| --- | --- | --- |
| `width` / `height` | integer (`px`) | Target dimensions. Omit one dimension to preserve aspect ratio. |
| `fit` | `cover` \| `contain` \| `scale-down` \| `fill` | How the image fits within `width` and `height`. |
| `quality` | `1..=100` | Lossy compression quality for WebP and JPEG output. |
| `gravity` | `center`, `north`, `south`, `east`, `west`, `fp:x:y` | Default crop anchor when the media record has no focal point set. |
| `dpr` | `"1.0"`..=`"3.0"` | Device pixel ratio multiplier (for example `"2.0"` for Retina variants). |
| `bg` | 6-digit hex (e.g. `"f5f3f0"`) | Background fill colour when flattening transparency or padding `contain`. |
| `grayscale` | `true` \| `false` | Converts the variant to greyscale (useful for monochrome portraits or partner logos). |
| `blur` | `"0.5"`..=`"20.0"` | Gaussian blur sigma (used by `lqip` for blur-in placeholders). |
| `sharpen` | `"0.5"`..=`"10.0"` | Unsharp-mask sigma after downscaling. |
| `rotate` | `0` \| `90` \| `180` \| `270` | Clockwise rotation in degrees. |
| `flip` | `"h"` \| `"v"` \| `"hv"` | Horizontal and/or vertical mirror flip. |
| `invert` | `true` \| `false` | Colour inversion filter. |

### Example `media-presets.toml`

```toml
# media-presets.toml
[presets.lqip]
width = 32
fit = "scale-down"
quality = 40
blur = "4.0"

[presets.thumb]
width = 320
height = 320
fit = "cover"
quality = 80

[presets.card]
width = 800
height = 600
fit = "cover"
quality = 80

[presets.portrait_bw]
width = 600
height = 750
fit = "cover"
quality = 82
grayscale = true

[presets.large]
width = 1600
fit = "scale-down"
quality = 82
```

```sh
MEDIA_PRESETS=./media-presets.toml seder
```

{% notice() %}
Murklet caches rendered derivatives on disk under `MEDIA_PATH` and serves them with HTTP cache headers, so each `(id, crop, focal_point, preset, format)` combination of a source file is processed once and reused across requests.
{% end %}

## Consuming media and blur-in loading

When a record references a `media` item via an `image` or `file` field, resolved API payloads return a structured asset object containing the original URL, metadata, focal point, optional crop box, and a `variants` map pointing to the `.webp` URL of every configured preset:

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
  "crop_x": 0.08,
  "crop_y": 0.05,
  "crop_w": 0.84,
  "crop_h": 0.9,
  "variants": {
    "card": "/media/0194f1c2-.../card.webp",
    "large": "/media/0194f1c2-.../large.webp",
    "lqip": "/media/0194f1c2-.../lqip.webp",
    "thumb": "/media/0194f1c2-.../thumb.webp"
  }
}
```

### Blur-in placeholder pattern

Consuming frontends can pair `variants.lqip` with `variants.large` (or `variants.card`) so the container renders a blurred colour preview immediately while the full image loads:

```html
<figure
  class="blur-frame"
  style="background-image: url('/media/0194f1c2-.../lqip.webp'); background-size: cover;"
>
  <img
    src="/media/0194f1c2-.../large.webp"
    alt="Timber desk with notebooks and morning light"
    width="2400"
    height="1600"
    loading="lazy"
    decoding="async"
  >
</figure>
```

Frontends that need a fallback format (for example JPEG for email clients or Open Graph tags) can swap `.webp` for `.jpg` or `.png` on any preset URL (for example `/media/{id}/card.jpg`).
