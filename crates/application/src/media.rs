//! Local storage and content checks for uploaded media originals (ADR 0049).

use std::fmt::Write as _;
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, SystemTime},
};

mod office;
mod scan;

pub use scan::{ScanError, Scanner};

/// A file type the media library accepts, recognised from its content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaKind {
    /// MIME type served for the kind.
    pub mime: &'static str,
    /// File extension used on disk.
    pub extension: &'static str,
}

const KINDS: [MediaKind; 12] = [
    MediaKind {
        mime: "image/jpeg",
        extension: "jpg",
    },
    MediaKind {
        mime: "image/png",
        extension: "png",
    },
    MediaKind {
        mime: "image/gif",
        extension: "gif",
    },
    MediaKind {
        mime: "image/webp",
        extension: "webp",
    },
    MediaKind {
        mime: "image/avif",
        extension: "avif",
    },
    MediaKind {
        mime: "image/svg+xml",
        extension: "svg",
    },
    MediaKind {
        mime: "application/pdf",
        extension: "pdf",
    },
    MediaKind {
        mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        extension: "docx",
    },
    MediaKind {
        mime: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        extension: "xlsx",
    },
    MediaKind {
        mime: "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        extension: "pptx",
    },
    MediaKind {
        mime: "text/csv",
        extension: "csv",
    },
    MediaKind {
        mime: "text/plain",
        extension: "txt",
    },
];

impl MediaKind {
    /// Maps a MIME type to a supported media kind.
    #[must_use]
    pub fn from_mime(mime: &str) -> Option<Self> {
        KINDS.into_iter().find(|kind| kind.mime == mime)
    }

    /// Recognises a supported file from its leading bytes, never from the
    /// client's file name or declared type.
    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        let starts = |prefix: &[u8]| bytes.starts_with(prefix);
        let mime = if starts(&[0xFF, 0xD8, 0xFF]) {
            "image/jpeg"
        } else if starts(b"\x89PNG\r\n\x1a\n") {
            "image/png"
        } else if starts(b"GIF87a") || starts(b"GIF89a") {
            "image/gif"
        } else if starts(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
            "image/webp"
        } else if bytes.get(4..8) == Some(b"ftyp")
            && matches!(bytes.get(8..12), Some(b"avif" | b"avis"))
        {
            "image/avif"
        } else if starts(b"%PDF-") {
            "application/pdf"
        } else if starts(b"PK\x03\x04") {
            // Office packages are ZIP files; anything else in a ZIP is refused.
            return office::inspect(bytes).and_then(Self::from_mime);
        } else if is_svg(bytes) {
            "image/svg+xml"
        } else {
            text_mime(bytes)?
        };
        Self::from_mime(mime)
    }

    /// Returns whether the kind is a raster image.
    #[must_use]
    pub fn is_raster(self) -> bool {
        self.mime.starts_with("image/") && self.mime != "image/svg+xml"
    }
}

/// Plain text is UTF-8 without control characters other than tab, newline
/// and carriage return. Markup is refused, as before: a file that opens with
/// `<` is HTML or XML, not a document. It is CSV when at least two lines
/// are present, the first few share one comma or semicolon count, and that
/// count is above zero. The heuristic only chooses between two text kinds.
fn text_mime(bytes: &[u8]) -> Option<&'static str> {
    let text = std::str::from_utf8(bytes)
        .ok()?
        .trim_start_matches('\u{feff}');
    if text.trim().is_empty()
        || text.trim_start().starts_with('<')
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
    {
        return None;
    }
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .take(20)
        .collect();
    let first = lines.first()?;
    if lines.len() < 2 {
        return Some("text/plain");
    }
    for delimiter in [',', ';'] {
        let count = first.matches(delimiter).count();
        if count > 0
            && lines
                .iter()
                .all(|line| line.matches(delimiter).count() == count)
        {
            return Some("text/csv");
        }
    }
    Some("text/plain")
}

/// An SVG is UTF-8 text whose first element, after an optional prolog,
/// comments and doctype, is `<svg`.
// ponytail: a prefix check, not an XML parse; the delivery headers sandbox
// any script an SVG contains, so a false positive cannot run code.
fn is_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(4096)];
    let Ok(text) = std::str::from_utf8(head).or_else(|error| {
        // The 4 KiB window may cut a multi-byte character.
        std::str::from_utf8(&head[..error.valid_up_to()])
    }) else {
        return false;
    };
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    loop {
        if let Some(after) = rest.strip_prefix("<?") {
            let Some(end) = after.find("?>") else {
                return false;
            };
            rest = after[end + 2..].trim_start();
        } else if let Some(after) = rest.strip_prefix("<!--") {
            let Some(end) = after.find("-->") else {
                return false;
            };
            rest = after[end + 3..].trim_start();
        } else if let Some(after) = rest.strip_prefix("<!DOCTYPE") {
            let Some(end) = after.find('>') else {
                return false;
            };
            rest = after[end + 1..].trim_start();
        } else {
            return rest
                .strip_prefix("<svg")
                .and_then(|after| after.chars().next())
                .is_some_and(|next| next.is_whitespace() || next == '>' || next == '/');
        }
    }
}

/// Delivery description of a media record for themes and API clients:
/// `id`, `url`, `title`, `alt`, `filename`, `mime`, `width`, `height` and
/// `focal_x`/`focal_y` when set. Drafts point at the authenticated route.
#[must_use]
pub fn asset_json(
    id: &str,
    data: &serde_json::Value,
    published: bool,
    presets: &[String],
    public_base: Option<&str>,
) -> Option<serde_json::Value> {
    let kind = MediaKind::from_mime(data["mime"].as_str()?)?;
    let base = if published { "/media" } else { "/admin/media" };
    let url = if published {
        // Documents may come from a separate origin; images stay on this one.
        let origin = public_base
            .filter(|_| !kind.mime.starts_with("image/"))
            .unwrap_or("");
        format!("{origin}/media/{id}/original.{}", kind.extension)
    } else {
        format!("{base}/{id}/original")
    };
    let mut asset = serde_json::json!({"id": id, "url": url, "mime": kind.mime});
    // WebP variants by preset name for raster images (ADR 0052).
    if kind.is_raster() && !presets.is_empty() {
        let variants: serde_json::Map<String, serde_json::Value> = presets
            .iter()
            .map(|preset| (preset.clone(), format!("{base}/{id}/{preset}.webp").into()))
            .collect();
        asset["variants"] = variants.into();
    }
    for key in [
        "title", "alt", "filename", "width", "height", "focal_x", "focal_y", "crop_x", "crop_y",
        "crop_w", "crop_h",
    ] {
        if let Some(value) = data.get(key).filter(|value| !value.is_null()) {
            asset[key] = value.clone();
        }
    }
    Some(asset)
}

/// How rich text shows an image described by [`asset_json`]: the `large`
/// variant when configured, else the original.
#[must_use]
pub fn image_source(asset: &serde_json::Value) -> Option<schema::rich_text::ImageSource> {
    asset["mime"]
        .as_str()?
        .starts_with("image/")
        .then(|| schema::rich_text::ImageSource {
            url: asset["variants"]["large"]
                .as_str()
                .or_else(|| asset["url"].as_str())
                .unwrap_or_default()
                .to_string(),
            alt: asset["alt"].as_str().map(str::to_string),
            width: asset["width"].as_u64(),
            height: asset["height"].as_u64(),
        })
}

/// Largest raster accepted, in pixels. Cropping decodes the whole image.
pub const MAX_IMAGE_PIXELS: u64 = 50_000_000;

/// Pixel dimensions read from the image header, when the format has them.
#[must_use]
pub fn dimensions(kind: MediaKind, bytes: &[u8]) -> Option<(u64, u64)> {
    if !kind.is_raster() {
        return None;
    }
    // imagesize misses some valid headers; the image crate reads the rest.
    let (width, height) = if let Ok(size) = imagesize::blob_size(bytes) {
        (size.width, size.height)
    } else {
        let (width, height) = image::ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()
            .ok()?
            .into_dimensions()
            .ok()?;
        (usize::try_from(width).ok()?, usize::try_from(height).ok()?)
    };
    Some((u64::try_from(width).ok()?, u64::try_from(height).ok()?))
}

/// Keeps the last path component of a client file name without control
/// characters, at most 255 characters long.
#[must_use]
pub fn clean_filename(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = base
        .chars()
        .filter(|character| !character.is_control())
        .take(255)
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "upload".to_string()
    } else {
        cleaned.to_string()
    }
}

/// Presets used when `MEDIA_PRESETS` does not name a file (ADR 0052, ADR 0080).
pub const DEFAULT_PRESETS: &str = r#"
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

[presets.large]
width = 1600
fit = "scale-down"
quality = 82

[presets.lqip]
width = 32
fit = "scale-down"
quality = 40
blur = "4.0"
"#;

/// Editorial framing extracted from a `media` record (focal point + optional crop box).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Framing {
    /// Focal point as fractions of width and height.
    pub focal_point: Option<(f64, f64)>,
    /// Crop rectangle, if the editor set one.
    pub crop: Option<CropBox>,
}

impl Framing {
    /// Reads framing from the fields of a `media` record.
    #[must_use]
    pub fn from_data(data: &serde_json::Value) -> Self {
        let focal_point = match (data["focal_x"].as_f64(), data["focal_y"].as_f64()) {
            (None, None) => None,
            (x, y) => Some((x.unwrap_or(0.5), y.unwrap_or(0.5))),
        };
        Self {
            focal_point,
            crop: CropBox::from_data(data),
        }
    }
}

/// Normalised non-destructive crop rectangle (`0.0..=1.0`, ADR 0080).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CropBox {
    /// Left edge as a fraction of the width.
    pub x: f64,
    /// Top edge as a fraction of the height.
    pub y: f64,
    /// Width as a fraction of the image width.
    pub w: f64,
    /// Height as a fraction of the image height.
    pub h: f64,
}

impl CropBox {
    /// Extracts a valid non-full crop rectangle from a media record's data.
    #[must_use]
    pub fn from_data(data: &serde_json::Value) -> Option<Self> {
        let x = data.get("crop_x")?.as_f64()?.clamp(0.0, 1.0);
        let y = data.get("crop_y")?.as_f64()?.clamp(0.0, 1.0);
        let w = data.get("crop_w")?.as_f64()?.clamp(0.0, 1.0);
        let h = data.get("crop_h")?.as_f64()?.clamp(0.0, 1.0);
        let max_w = (1.0 - x).max(0.0);
        let max_h = (1.0 - y).max(0.0);
        let w = w.min(max_w);
        let h = h.min(max_h);
        if w < 0.01 || h < 0.01 {
            return None;
        }
        if x <= 0.001 && y <= 0.001 && w >= 0.998 && h >= 0.998 {
            return None;
        }
        Some(Self { x, y, w, h })
    }

    /// Remaps a full-image focal point into coordinates relative to this crop.
    #[must_use]
    pub fn remap_focal(&self, fx: f64, fy: f64) -> (f64, f64) {
        (
            ((fx - self.x) / self.w).clamp(0.0, 1.0),
            ((fy - self.y) / self.h).clamp(0.0, 1.0),
        )
    }

    /// Stable filename-safe tag rounded to thousandths (matching focal precision).
    fn cache_tag(&self) -> String {
        let q = |v: f64| scaled(v.clamp(0.0, 1.0), 1000);
        format!("{}-{}-{}-{}", q(self.x), q(self.y), q(self.w), q(self.h))
    }
}

/// Scales a fraction of an image dimension to whole pixels.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "float-to-int casts saturate and callers clamp to the image bounds"
)]
fn scaled(fraction: f64, size: u32) -> u32 {
    (fraction * f64::from(size)).round() as u32
}

/// Output formats a derivative URL may request, by file extension.
const VARIANT_FORMATS: [(&str, &str); 4] = [
    ("webp", "webp"),
    ("jpg", "jpeg"),
    ("jpeg", "jpeg"),
    ("png", "png"),
];

/// Default maximum disk budget for cached cropped originals (`originals/_crops/`): 256 MiB.
pub const DEFAULT_CROP_CACHE_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// How often the background sweep prunes `originals/_crops/` when over budget.
const CROP_SWEEP_INTERVAL: Duration = Duration::from_mins(30);

/// Originals on the local filesystem under `root/originals/{id}.{ext}`,
/// with derivatives from an embedded Murklet (ADR 0048, ADR 0052).
#[derive(Clone)]
pub struct MediaStore {
    root: PathBuf,
    max_bytes: usize,
    crop_cache_max_bytes: u64,
    crop_locks: Arc<tokio::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    crop_decodes: Arc<AtomicUsize>,
    derivatives: Option<Derivatives>,
    s3: Option<crate::s3::S3Config>,
    scanner: Option<Scanner>,
    public_base: Option<String>,
}

#[derive(Clone)]
struct Derivatives {
    murklet: murklet::Murklet,
    presets: Vec<String>,
}

impl std::fmt::Debug for MediaStore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MediaStore")
            .field("root", &self.root)
            .field("max_bytes", &self.max_bytes)
            .field("presets", &self.preset_names())
            .finish_non_exhaustive()
    }
}

/// Quotes a value as a TOML basic string.
fn toml_string(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('"');
    for character in value.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            character if character.is_control() => {
                let _ = write!(quoted, "\\u{:04X}", u32::from(character));
            }
            character => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

impl MediaStore {
    /// Creates a store under `root` accepting originals up to `max_bytes`.
    pub fn new(root: impl Into<PathBuf>, max_bytes: usize) -> Self {
        Self {
            root: root.into(),
            max_bytes,
            crop_cache_max_bytes: DEFAULT_CROP_CACHE_MAX_BYTES,
            crop_locks: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
            crop_decodes: Arc::new(AtomicUsize::new(0)),
            derivatives: None,
            s3: None,
            scanner: None,
            public_base: None,
        }
    }

    /// Sets the maximum total size in bytes retained under `originals/_crops/`.
    #[must_use]
    pub fn with_crop_cache_max_bytes(mut self, max_bytes: u64) -> Self {
        self.crop_cache_max_bytes = max_bytes;
        self
    }

    #[cfg(test)]
    pub(crate) fn crop_decode_count(&self) -> usize {
        self.crop_decodes.load(Ordering::SeqCst)
    }

    /// Scans every upload with a `clamd` daemon before it is stored (ADR 0086).
    #[must_use]
    pub fn with_scanner(mut self, scanner: Scanner) -> Self {
        self.scanner = Some(scanner);
        self
    }

    /// Serves published documents from another origin, such as
    /// `https://files.example.org`. Images stay on the site's own origin.
    ///
    /// # Errors
    ///
    /// Returns a message if the URL is not a usable public base.
    pub fn with_public_base(mut self, base: &str) -> Result<Self, String> {
        let base = base.trim();
        let valid = (base.starts_with("https://") || base.starts_with("http://"))
            && !base.ends_with('/')
            && base.len() > "https://".len()
            && !base.contains(|c: char| c.is_whitespace() || c == '?' || c == '#');
        let host_and_path = base.split_once("://").map_or("", |(_, rest)| rest);
        if !valid || host_and_path.contains('/') {
            return Err(
                "MEDIA_PUBLIC_URL must be an origin such as https://files.example.org, without a path"
                    .to_string(),
            );
        }
        self.public_base = Some(base.to_string());
        Ok(self)
    }

    /// Base URL under which media is served publicly, if configured.
    #[must_use]
    pub fn public_base(&self) -> Option<&str> {
        self.public_base.as_deref()
    }

    pub(crate) fn scanner(&self) -> Option<&Scanner> {
        self.scanner.as_ref()
    }

    /// Attaches an optional S3-compatible object store (Cloudflare R2, Hetzner,
    /// B2, `MinIO`, AWS S3) for durable stateless originals (ADR 0081 Pillar 3).
    #[must_use]
    pub fn with_s3(mut self, s3: crate::s3::S3Config) -> Self {
        self.s3 = Some(s3);
        self
    }

    /// Enables image derivatives through an embedded Murklet. `presets` is
    /// TOML with `[presets.<name>]` tables, validated by Murklet. Variants
    /// are cached under `root/cache`.
    ///
    /// # Errors
    ///
    /// Returns a message if the originals directory, the presets or the derivative engine cannot be set up.
    pub fn with_derivatives(mut self, presets: &str) -> Result<Self, String> {
        std::fs::create_dir_all(self.root.join("originals"))
            .map_err(|error| format!("cannot create the media originals directory: {error}"))?;
        // ponytail: one hour like originals, so unpublishing takes effect
        // within that time; versioned URLs would allow immutable caching.
        let config = format!(
            "[server]\ncache_control = \"public, max-age=3600\"\nmetrics_enabled = false\n\n[cache]\ndir = {}\n\n[limits]\nmax_input_bytes = {}\nmax_decoded_pixels = {}\n\n[origins.local]\nenabled = true\nroot = {}\n\n{presets}\n",
            toml_string(&self.root.join("cache").to_string_lossy()),
            self.max_bytes,
            MAX_IMAGE_PIXELS,
            toml_string(&self.root.to_string_lossy()),
        );
        let config = murklet::policy::MurkletConfig::from_toml_str(&config)
            .map_err(|error| format!("invalid media presets: {error}"))?;
        let murklet = murklet::Murklet::from_config(&config)
            .map_err(|error| format!("cannot start image derivatives: {error}"))?;
        let presets = murklet.preset_names().map(str::to_string).collect();
        self.derivatives = Some(Derivatives { murklet, presets });
        Ok(self)
    }

    /// Configured preset names; empty when derivatives are off.
    #[must_use]
    pub fn preset_names(&self) -> &[String] {
        self.derivatives
            .as_ref()
            .map_or(&[], |derivatives| &derivatives.presets)
    }

    /// Serves a derivative of a raster original through Murklet. `None`
    /// means there is no such variant: derivatives are off, the original is
    /// not a raster image, or the preset or format is unknown.
    // The checksum is the eighth input; grouping the request fields would only move it.
    #[expect(
        clippy::too_many_arguments,
        reason = "variant parameters are distinct transform inputs"
    )]
    pub async fn variant(
        &self,
        id: &str,
        kind: MediaKind,
        preset: &str,
        extension: &str,
        framing: Framing,
        headers: &axum::http::HeaderMap,
        expected_sha256: Option<&str>,
    ) -> Option<axum::response::Response> {
        let derivatives = self.derivatives.as_ref()?;
        let format = VARIANT_FORMATS
            .iter()
            .find(|(candidate, _)| *candidate == extension)?
            .1;
        if !kind.is_raster()
            || !derivatives.presets.iter().any(|name| name == preset)
            || !id.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return None;
        }
        let source = self.local_original(id, kind, expected_sha256).await.ok()?;
        let name = source.file_name()?.to_str()?.to_string();
        let (source_rel, effective_focal) = match framing.crop {
            Some(rect) => {
                let rel = self.ensure_cropped_source(source, kind, rect).await?;
                let remapped = framing.focal_point.map(|(fx, fy)| rect.remap_focal(fx, fy));
                (rel, remapped)
            }
            None => (format!("originals/{name}"), framing.focal_point),
        };
        let mut query = format!("url={source_rel}&preset={preset}&f={format}");
        if let Some((x, y)) = effective_focal {
            // Murklet accepts at most three decimal places.
            let _ = write!(
                query,
                "&gravity=fp:{:.3}:{:.3}",
                x.clamp(0.0, 1.0),
                y.clamp(0.0, 1.0)
            );
        }
        Some(derivatives.murklet.load(&query, headers).await)
    }

    /// Crops the stored raster original once into a content-keyed PNG under
    /// `originals/_crops/` so Murklet can apply any preset on top (ADR 0080).
    /// Concurrent requests for the same crop key coalesce behind a per-key
    /// single-flight lock so the source image is decoded only once.
    async fn ensure_cropped_source(
        &self,
        src: PathBuf,
        kind: MediaKind,
        rect: CropBox,
    ) -> Option<String> {
        let tag = rect.cache_tag();
        let stem = src.file_stem()?.to_str()?;
        let rel = format!("originals/_crops/{stem}-{tag}.png");
        let dst = self.root.join(&rel);
        if tokio::fs::try_exists(&dst).await.unwrap_or(false) {
            return Some(rel);
        }
        let key_lock = {
            let mut locks = self.crop_locks.lock().await;
            Arc::clone(
                locks
                    .entry(rel.clone())
                    .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
            )
        };
        let guard = key_lock.lock().await;
        // Re-check after acquiring the per-key lock: an earlier flight may have
        // written the cropped PNG while we waited.
        if tokio::fs::try_exists(&dst).await.unwrap_or(false) {
            drop(guard);
            self.release_crop_lock(&rel, &key_lock).await;
            return Some(rel);
        }
        let decodes = Arc::clone(&self.crop_decodes);
        let cropped_ok = tokio::task::spawn_blocking(move || -> Result<(), String> {
            decodes.fetch_add(1, Ordering::SeqCst);
            let bytes = std::fs::read(&src).map_err(|error| error.to_string())?;
            // The same pixel budget as upload, checked on the header before any decode.
            match dimensions(kind, &bytes) {
                Some((width, height)) if width.saturating_mul(height) <= MAX_IMAGE_PIXELS => {}
                _ => {
                    return Err(
                        "the image is over the pixel budget or its header cannot be read"
                            .to_string(),
                    );
                }
            }
            // Decode with explicit limits, so a crafted header cannot force a huge allocation.
            let mut reader = image::ImageReader::new(std::io::Cursor::new(&bytes))
                .with_guessed_format()
                .map_err(|error| error.to_string())?;
            let mut limits = image::Limits::default();
            limits.max_alloc = Some(512 * 1024 * 1024);
            reader.limits(limits);
            let source = reader.decode().map_err(|error| error.to_string())?;
            let img_w = source.width();
            let img_h = source.height();
            if img_w == 0 || img_h == 0 {
                return Err("empty image".to_string());
            }
            let px = scaled(rect.x, img_w).min(img_w - 1);
            let py = scaled(rect.y, img_h).min(img_h - 1);
            let pw = scaled(rect.w, img_w).max(1).min(img_w - px);
            let ph = scaled(rect.h, img_h).max(1).min(img_h - py);
            let sub = source.crop_imm(px, py, pw, ph);
            if let Some(parent) = dst.parent() {
                std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
            // Unique per call, so concurrent crops of one image never share a temp file.
            let tmp = dst.with_extension(format!("{}.partial.png", unique_suffix()));
            sub.save_with_format(&tmp, image::ImageFormat::Png)
                .map_err(|error| error.to_string())?;
            std::fs::rename(&tmp, &dst).map_err(|error| error.to_string())?;
            Ok(())
        })
        .await
        .is_ok_and(|result| result.is_ok());
        drop(guard);
        self.release_crop_lock(&rel, &key_lock).await;
        cropped_ok.then_some(rel)
    }

    async fn release_crop_lock(&self, key: &str, lock: &Arc<tokio::sync::Mutex<()>>) {
        let mut locks = self.crop_locks.lock().await;
        if locks
            .get(key)
            .is_some_and(|entry| Arc::ptr_eq(entry, lock) && Arc::strong_count(entry) == 2)
        {
            locks.remove(key);
        }
    }

    /// Evicts oldest cropped source PNGs under `originals/_crops/` until the
    /// directory fits within `self.crop_cache_max_bytes`. Returns the total
    /// number of bytes reclaimed.
    ///
    /// # Errors
    ///
    /// Fails if the crop cache cannot be read or a file cannot be removed.
    pub async fn sweep_crop_cache(&self) -> io::Result<u64> {
        let dir = self.root.join("originals").join("_crops");
        let mut entries = match tokio::fs::read_dir(&dir).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(error) => return Err(error),
        };
        let mut files: Vec<(PathBuf, String, u64, SystemTime)> = Vec::new();
        let mut total_bytes = 0u64;
        while let Some(entry) = entries.next_entry().await? {
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            // Cache files are written by this store with lower-case extensions.
            #[expect(
                clippy::case_sensitive_file_extension_comparisons,
                reason = "own names"
            )]
            let foreign = !name.ends_with(".png") || name.ends_with(".partial.png");
            if foreign {
                continue;
            }
            let Ok(meta) = entry.metadata().await else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let len = meta.len();
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            total_bytes = total_bytes.saturating_add(len);
            files.push((entry.path(), name, len, modified));
        }
        if total_bytes <= self.crop_cache_max_bytes {
            return Ok(0);
        }
        // Evict oldest files first (FIFO by modification time, deterministic tie-breaker).
        files.sort_by(|a, b| a.3.cmp(&b.3).then_with(|| a.1.cmp(&b.1)));
        let mut reclaimed = 0u64;
        for (path, name, len, _) in files {
            if total_bytes <= self.crop_cache_max_bytes {
                break;
            }
            if let Some(derivatives) = &self.derivatives {
                let _ = derivatives
                    .murklet
                    .purge(&format!("originals/_crops/{name}"))
                    .await;
            }
            match tokio::fs::remove_file(&path).await {
                Ok(()) => {
                    total_bytes = total_bytes.saturating_sub(len);
                    reclaimed = reclaimed.saturating_add(len);
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    total_bytes = total_bytes.saturating_sub(len);
                }
                Err(_) => {}
            }
        }
        Ok(reclaimed)
    }

    /// Drops cached variants and cropped sources of an original.
    ///
    /// # Errors
    ///
    /// Returns a message if a stored copy cannot be deleted.
    pub async fn purge(
        &self,
        id: &str,
        kind: MediaKind,
        checksums: &[String],
    ) -> Result<(), String> {
        self.remove_cropped_sources(id).await;
        let Some(derivatives) = &self.derivatives else {
            return Ok(());
        };
        let versions = checksums.iter().map(|sha| format!("{id}-{sha}"));
        for stem in std::iter::once(id.to_string()).chain(versions) {
            derivatives
                .murklet
                .purge(&format!("originals/{stem}.{}", kind.extension))
                .await
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    async fn remove_cropped_sources(&self, id: &str) {
        if !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return;
        }
        let dir = self.root.join("originals").join("_crops");
        let prefix = format!("{id}-");
        let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
            return;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            if let Some(name) = entry.file_name().to_str() {
                if name.starts_with(&prefix) {
                    if let Some(derivatives) = &self.derivatives {
                        let _ = derivatives
                            .murklet
                            .purge(&format!("originals/_crops/{name}"))
                            .await;
                    }
                    let _ = tokio::fs::remove_file(entry.path()).await;
                }
            }
        }
    }

    /// Starts Murklet's cache eviction sweep (when configured) and a periodic
    /// sweep of `originals/_crops/` to enforce `crop_cache_max_bytes`.
    #[must_use]
    pub fn spawn_eviction_sweep(&self) -> Option<tokio::task::JoinHandle<()>> {
        let murklet_sweep = self
            .derivatives
            .as_ref()
            .and_then(|derivatives| derivatives.murklet.spawn_eviction_sweep());
        let store = self.clone();
        Some(tokio::spawn(async move {
            let _murklet_sweep = murklet_sweep;
            let mut interval = tokio::time::interval(CROP_SWEEP_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            interval.tick().await;
            loop {
                interval.tick().await;
                if let Err(error) = store.sweep_crop_cache().await {
                    tracing::error!(error = %error, "Crop cache eviction sweep failed");
                }
            }
        }))
    }

    /// Largest accepted upload in bytes.
    #[must_use]
    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    fn path(&self, id: &str, kind: MediaKind) -> Option<PathBuf> {
        // Record IDs are lowercase hex; anything else never reaches the disk.
        id.bytes().all(|byte| byte.is_ascii_hexdigit()).then(|| {
            self.root
                .join("originals")
                .join(format!("{id}.{}", kind.extension))
        })
    }

    /// Writes through a temporary file and renames it, so a reader never
    /// sees a partial original. When S3 is configured, also uploads the
    /// durable copy to S3.
    ///
    /// # Errors
    ///
    /// Fails if the identifier is invalid or writing the file or S3 object fails.
    pub async fn write(&self, id: &str, kind: MediaKind, bytes: &[u8]) -> io::Result<()> {
        let path = self.path(id, kind).ok_or_else(invalid_id)?;
        self.store(path, kind, bytes).await
    }

    /// Stores replacement content under its checksum, leaving earlier files in place, since
    /// published and historical snapshots still name them (ADR 0098).
    ///
    /// # Errors
    ///
    /// Fails if the identifier is invalid or writing the file or S3 object fails.
    pub async fn write_version(&self, id: &str, kind: MediaKind, bytes: &[u8]) -> io::Result<()> {
        let path = self
            .path(id, kind)
            .ok_or_else(invalid_id)?
            .with_file_name(format!(
                "{id}-{}.{}",
                crate::s3::sha256_hex(bytes),
                kind.extension
            ));
        self.store(path, kind, bytes).await
    }

    async fn store(&self, path: PathBuf, kind: MediaKind, bytes: &[u8]) -> io::Result<()> {
        write_atomic(&path, bytes).await?;
        if let Some(s3) = self.s3.clone() {
            let name = path.file_name().and_then(|name| name.to_str());
            let key = format!("originals/{}", name.ok_or_else(invalid_id)?);
            let payload = bytes.to_vec();
            let mime = kind.mime.to_string();
            tokio::task::spawn_blocking(move || s3.put_object(&key, &payload, &mime))
                .await
                .map_err(io::Error::other)??;
        }
        Ok(())
    }

    /// The local file holding the content of `id` whose checksum is `sha256`, fetched from S3
    /// if need be (ADR 0098). A replacement is stored as `{id}-{sha256}.{ext}`; an upload is
    /// stored as `{id}.{ext}` and served for a checksum only after its content matches it, then
    /// linked under the checksum name so it is read once.
    async fn local_original(
        &self,
        id: &str,
        kind: MediaKind,
        sha256: Option<&str>,
    ) -> io::Result<PathBuf> {
        let plain = self.path(id, kind).ok_or_else(invalid_id)?;
        let Some(sha) = sha256.filter(|sha| is_sha256(sha)) else {
            let key = format!("originals/{id}.{}", kind.extension);
            if tokio::fs::try_exists(&plain).await? || self.hydrate(key, &plain, kind, None).await {
                return Ok(plain);
            }
            return Err(io::ErrorKind::NotFound.into());
        };
        let name = format!("{id}-{sha}.{}", kind.extension);
        let versioned = self.root.join("originals").join(&name);
        if tokio::fs::try_exists(&versioned).await? {
            return Ok(versioned);
        }
        match tokio::fs::read(&plain).await {
            Ok(bytes) if crate::s3::sha256_hex(&bytes) == sha => {
                // A link costs no space and keeps the file where an older release looks.
                if tokio::fs::hard_link(&plain, &versioned).await.is_err()
                    && !tokio::fs::try_exists(&versioned).await?
                {
                    write_atomic(&versioned, &bytes).await?;
                }
                return Ok(versioned);
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        for key in [name, format!("{id}.{}", kind.extension)] {
            let key = format!("originals/{key}");
            if self.hydrate(key, &versioned, kind, Some(sha)).await {
                return Ok(versioned);
            }
        }
        Err(io::ErrorKind::NotFound.into())
    }

    /// Copies an S3 object to `path`. `false` when S3 is not configured, the object is missing,
    /// or it is not the original that was stored.
    async fn hydrate(
        &self,
        key: String,
        path: &Path,
        kind: MediaKind,
        expected_sha256: Option<&str>,
    ) -> bool {
        let Some(s3) = self.s3.clone() else {
            return false;
        };
        let object = key.clone();
        let fetched = tokio::task::spawn_blocking(move || s3.get_object(&object))
            .await
            .ok()
            .and_then(Result::ok)
            .flatten();
        let Some(bytes) = fetched else {
            return false;
        };
        // Cache only what is the original we stored: same content type, size limit
        // respected. A mismatched or oversized object is never written locally.
        if MediaKind::sniff(&bytes) != Some(kind) || bytes.len() > self.max_bytes {
            return false;
        }
        // The record names the checksum of the original it was stored with. Another image of
        // the same type under the same key is refused here, before anything is cached.
        if let Some(expected) = expected_sha256 {
            if crate::s3::sha256_hex(&bytes) != expected {
                tracing::error!(key = %key, "Media original in S3 does not match its recorded checksum");
                return false;
            }
        }
        write_atomic(path, &bytes).await.is_ok()
    }

    /// Resolves the local filesystem path and byte size of a stored original,
    /// hydrating it from S3 if needed, without reading its contents into RAM.
    ///
    /// # Errors
    ///
    /// Fails on an invalid identifier, or a filesystem or S3 error other than a missing file.
    pub async fn locate(
        &self,
        id: &str,
        kind: MediaKind,
        expected_sha256: Option<&str>,
    ) -> io::Result<(PathBuf, u64)> {
        let path = self.local_original(id, kind, expected_sha256).await?;
        let size = tokio::fs::metadata(&path).await?.len();
        Ok((path, size))
    }

    /// # Errors
    ///
    /// Fails on an invalid identifier, or a filesystem or S3 error other than a missing file.
    pub async fn read(
        &self,
        id: &str,
        kind: MediaKind,
        expected_sha256: Option<&str>,
    ) -> io::Result<Vec<u8>> {
        tokio::fs::read(self.local_original(id, kind, expected_sha256).await?).await
    }

    /// Removes every stored file of a record: the upload and the replacements named by
    /// `checksums`. S3 goes first; a failed S3 delete is returned and the local copies are
    /// kept, so the caller can retry.
    ///
    /// # Errors
    ///
    /// Fails if a file exists but cannot be removed, or an S3 deletion fails.
    pub async fn remove(&self, id: &str, kind: MediaKind, checksums: &[String]) -> io::Result<()> {
        let plain = self.path(id, kind).ok_or_else(invalid_id)?;
        if let Some(s3) = self.s3.clone() {
            let mut keys = vec![format!("originals/{id}.{}", kind.extension)];
            keys.extend(
                checksums
                    .iter()
                    .filter(|sha| is_sha256(sha))
                    .map(|sha| format!("originals/{id}-{sha}.{}", kind.extension)),
            );
            tokio::task::spawn_blocking(move || {
                keys.iter().try_for_each(|key| s3.delete_object(key))
            })
            .await
            .map_err(io::Error::other)??;
        }
        let prefix = format!("{id}-");
        let mut files = vec![plain.clone()];
        if let Some(mut entries) = match tokio::fs::read_dir(plain.with_file_name("")).await {
            Ok(entries) => Some(entries),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        } {
            while let Some(entry) = entries.next_entry().await? {
                if entry.file_name().to_string_lossy().starts_with(&prefix) {
                    files.push(entry.path());
                }
            }
        }
        for file in files {
            match tokio::fs::remove_file(file).await {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                result => result?,
            }
        }
        Ok(())
    }
}

fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Writes through a uniquely named temporary file, so a reader never sees a partial original
/// and concurrent writers never share one.
async fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let directory = path.parent().unwrap_or(Path::new("."));
    tokio::fs::create_dir_all(directory).await?;
    let temporary = directory.join(format!(".{}.partial", unique_suffix()));
    tokio::fs::write(&temporary, bytes).await?;
    if let Err(error) = tokio::fs::rename(&temporary, path).await {
        let _ = tokio::fs::remove_file(&temporary).await;
        return Err(error);
    }
    Ok(())
}

fn invalid_id() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "invalid media record ID")
}

/// A process-unique suffix for temporary files: pid, a counter and the clock.
fn unique_suffix() -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let sequence = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{}-{sequence}-{nanos}", std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_take_the_public_origin_and_images_stay_local() {
        let data = |mime: &str| serde_json::json!({"mime": mime});
        let pdf = asset_json(
            "abc",
            &data("application/pdf"),
            true,
            &[],
            Some("https://files.example.org"),
        )
        .unwrap();
        assert_eq!(
            pdf["url"],
            "https://files.example.org/media/abc/original.pdf"
        );
        let png = asset_json(
            "abc",
            &data("image/png"),
            true,
            &[],
            Some("https://files.example.org"),
        )
        .unwrap();
        assert_eq!(png["url"], "/media/abc/original.png");
        let draft = asset_json(
            "abc",
            &data("application/pdf"),
            false,
            &[],
            Some("https://files.example.org"),
        )
        .unwrap();
        assert_eq!(draft["url"], "/admin/media/abc/original");
    }

    #[test]
    fn public_origin_must_be_a_bare_origin() {
        let store = || MediaStore::new("/tmp/unused", 1024);
        for good in ["https://files.example.org", "http://localhost:8080"] {
            assert!(store().with_public_base(good).is_ok(), "{good}");
        }
        for bad in [
            "files.example.org",
            "https://files.example.org/",
            "https://files.example.org/docs",
            "https://files.example.org?x=1",
            "https://",
            "ftp://files.example.org",
        ] {
            assert!(store().with_public_base(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn recognises_plain_text_and_csv_by_content() {
        assert_eq!(
            MediaKind::sniff(b"Hello, world.\n").unwrap().extension,
            "txt"
        );
        assert_eq!(MediaKind::sniff(b"a,b\n").unwrap().mime, "text/plain");
        let csv = b"name,amount\nHarbour,12\nQuay,7\n";
        assert_eq!(MediaKind::sniff(csv).unwrap().mime, "text/csv");
        let semicolons = "nazwa;kwota\nPort;12\n".as_bytes();
        assert_eq!(MediaKind::sniff(semicolons).unwrap().mime, "text/csv");
        // Uneven delimiter counts are plain text, not CSV.
        assert_eq!(MediaKind::sniff(b"a,b\nc\n").unwrap().mime, "text/plain");
    }

    #[test]
    fn refuses_binary_empty_and_non_utf8_text() {
        assert_eq!(MediaKind::sniff(b""), None);
        assert_eq!(MediaKind::sniff(b"   \n\t "), None);
        assert_eq!(MediaKind::sniff(b"text with a \x00 nul"), None);
        assert_eq!(MediaKind::sniff(b"bell \x07 inside"), None);
        assert_eq!(MediaKind::sniff(b"caf\xe9 in latin-1"), None);
    }

    #[test]
    fn markup_is_refused_not_stored_as_text() {
        assert_eq!(
            MediaKind::sniff(b"<!doctype html><script>alert(1)</script>"),
            None
        );
        assert_eq!(MediaKind::sniff(b"  \n<p>page</p>"), None);
    }

    #[test]
    fn legacy_office_containers_are_refused() {
        let ole2 = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0, 0, 0, 0];
        assert_eq!(MediaKind::sniff(&ole2), None);
    }

    #[test]
    fn recognises_supported_files_by_content() {
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x03\0\0\0\x02\x08\x06\0\0\0";
        let kind = MediaKind::sniff(png).unwrap();
        assert_eq!(kind.mime, "image/png");
        assert_eq!(dimensions(kind, png), Some((3, 2)));
        assert_eq!(MediaKind::sniff(b"%PDF-1.7\n").unwrap().extension, "pdf");
        assert_eq!(
            MediaKind::sniff(b"\xef\xbb\xbf<?xml version='1.0'?>\n<!-- logo -->\n<svg xmlns='x'/>")
                .unwrap()
                .mime,
            "image/svg+xml"
        );
        for rejected in [
            &b"<html><svg></svg></html>"[..],
            b"<svgx/>",
            b"MZ\x90\0",
            b"",
        ] {
            assert_eq!(MediaKind::sniff(rejected), None, "{rejected:?}");
        }
        // A truncated GIF header is plain ASCII, so it is text, not a GIF.
        assert_eq!(MediaKind::sniff(b"GIF8").unwrap().mime, "text/plain");
    }

    #[test]
    fn cleans_client_file_names() {
        assert_eq!(
            clean_filename("C:\\Users\\a\\Zdjęcie 1.png"),
            "Zdjęcie 1.png"
        );
        assert_eq!(clean_filename("../../etc/passwd"), "passwd");
        assert_eq!(clean_filename("a\u{0}b\n.jpg"), "ab.jpg");
        assert_eq!(clean_filename(".."), "upload");
        assert_eq!(clean_filename(&"x".repeat(300)).len(), 255);
    }

    #[tokio::test]
    async fn stores_originals_only_under_hex_ids() {
        let root = std::env::temp_dir().join(format!("seder-media-{}", std::process::id()));
        let store = MediaStore::new(&root, 1024);
        let kind = MediaKind::from_mime("image/png").unwrap();
        store.write("ab12", kind, b"data").await.unwrap();
        assert_eq!(store.read("ab12", kind, None).await.unwrap(), b"data");
        assert!(store.write("../x", kind, b"data").await.is_err());
        store.remove("ab12", kind, &[]).await.unwrap();
        store.remove("ab12", kind, &[]).await.unwrap();
        assert!(store.read("ab12", kind, None).await.is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn concurrent_writes_of_one_original_do_not_share_a_temp_file() {
        let root = std::env::temp_dir().join(format!("seder-media-{}", unique_suffix()));
        let store = std::sync::Arc::new(MediaStore::new(&root, 1024 * 1024));
        let kind = MediaKind {
            mime: "image/png",
            extension: "png",
        };
        let id = "abcdef0123";
        let mut handles = Vec::new();
        for n in 0..8u8 {
            let store = std::sync::Arc::clone(&store);
            handles.push(tokio::spawn(async move {
                store.write(id, kind, &[n; 64]).await
            }));
        }
        for handle in handles {
            handle.await.unwrap().unwrap();
        }
        let bytes = store.read(id, kind, None).await.unwrap();
        assert_eq!(bytes.len(), 64);
        assert!(bytes.iter().all(|b| *b == bytes[0]));
        let leftovers: Vec<_> = std::fs::read_dir(root.join("originals"))
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".partial"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn concurrent_crop_requests_decode_the_source_once() {
        let root = std::env::temp_dir().join(format!("seder-crop-sf-{}", unique_suffix()));
        let store = Arc::new(MediaStore::new(&root, 4 * 1024 * 1024));
        let kind = MediaKind::from_mime("image/png").unwrap();

        // Build a valid 32x32 PNG in memory.
        let mut png_bytes = Vec::new();
        let img = image::RgbaImage::from_pixel(32, 32, image::Rgba([10, 40, 90, 255]));
        image::DynamicImage::ImageRgba8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut png_bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        let id = "abcdef1234";
        store.write(id, kind, &png_bytes).await.unwrap();

        let rect = CropBox {
            x: 0.1,
            y: 0.1,
            w: 0.5,
            h: 0.5,
        };
        let barrier = Arc::new(tokio::sync::Barrier::new(20));
        let mut handles = Vec::new();
        for _ in 0..20 {
            let store = Arc::clone(&store);
            let barrier = Arc::clone(&barrier);
            handles.push(tokio::spawn(async move {
                barrier.wait().await;
                let source = store.path(id, kind).unwrap();
                store.ensure_cropped_source(source, kind, rect).await
            }));
        }
        for handle in handles {
            let rel = handle.await.unwrap();
            assert!(rel.is_some(), "all 20 callers must receive the crop path");
        }
        assert_eq!(
            store.crop_decode_count(),
            1,
            "single-flight lock must ensure only one decode runs for 20 concurrent requests"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn sweep_crop_cache_evicts_oldest_entries_above_budget() {
        let root = std::env::temp_dir().join(format!("seder-crop-gc-{}", unique_suffix()));
        let crops_dir = root.join("originals").join("_crops");
        std::fs::create_dir_all(&crops_dir).unwrap();

        // Write three cropped PNGs of 100 bytes each with distinct modification times.
        let names = [
            "aaa1-0-0-500-500.png",
            "bbb2-0-0-500-500.png",
            "ccc3-0-0-500-500.png",
        ];
        for name in names {
            std::fs::write(crops_dir.join(name), vec![b'x'; 100]).unwrap();
            // Sleep briefly so filesystem mtimes differ monotonically.
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        // Budget allows at most 150 bytes (so only the newest 100-byte entry fits).
        let store = MediaStore::new(&root, 1024 * 1024).with_crop_cache_max_bytes(150);
        let reclaimed = store.sweep_crop_cache().await.unwrap();
        assert_eq!(reclaimed, 200);
        assert!(!crops_dir.join(names[0]).exists());
        assert!(!crops_dir.join(names[1]).exists());
        assert!(crops_dir.join(names[2]).exists());

        // Second sweep is a no-op once within budget.
        assert_eq!(store.sweep_crop_cache().await.unwrap(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod pixel_limit_tests {
    use super::*;

    #[test]
    fn header_dimensions_are_read_without_decoding() {
        // A PNG header claiming 40000 x 40000 pixels: rejected by the upload check
        // before any decode, since 1.6e9 pixels exceed MAX_IMAGE_PIXELS.
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&[0, 0, 0, 13]);
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&40_000u32.to_be_bytes());
        png.extend_from_slice(&40_000u32.to_be_bytes());
        png.extend_from_slice(&[8, 2, 0, 0, 0]);
        let kind = MediaKind::sniff(&png).expect("png");
        let (w, h) = dimensions(kind, &png).expect("dimensions");
        assert!(w * h > MAX_IMAGE_PIXELS);
    }
}
