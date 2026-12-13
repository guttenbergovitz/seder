//! Local storage and content checks for uploaded media originals (ADR 0049).

use std::{
    io,
    path::{Path, PathBuf},
};

/// A file type the media library accepts, recognised from its content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaKind {
    pub mime: &'static str,
    pub extension: &'static str,
}

const KINDS: [MediaKind; 7] = [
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
];

impl MediaKind {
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
        } else if is_svg(bytes) {
            "image/svg+xml"
        } else {
            return None;
        };
        Self::from_mime(mime)
    }

    pub fn is_raster(self) -> bool {
        self.mime.starts_with("image/") && self.mime != "image/svg+xml"
    }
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
pub fn asset_json(
    id: &str,
    data: &serde_json::Value,
    published: bool,
    presets: &[String],
) -> Option<serde_json::Value> {
    let kind = MediaKind::from_mime(data["mime"].as_str()?)?;
    let base = if published { "/media" } else { "/admin/media" };
    let url = if published {
        format!("{base}/{id}/original.{}", kind.extension)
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
        "title", "alt", "filename", "width", "height", "focal_x", "focal_y",
    ] {
        if let Some(value) = data.get(key).filter(|value| !value.is_null()) {
            asset[key] = value.clone();
        }
    }
    Some(asset)
}

/// Pixel dimensions read from the image header, when the format has them.
pub fn dimensions(kind: MediaKind, bytes: &[u8]) -> Option<(u64, u64)> {
    if !kind.is_raster() {
        return None;
    }
    let size = imagesize::blob_size(bytes).ok()?;
    Some((
        u64::try_from(size.width).ok()?,
        u64::try_from(size.height).ok()?,
    ))
}

/// Keeps the last path component of a client file name without control
/// characters, at most 255 characters long.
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

/// Presets used when `MEDIA_PRESETS` does not name a file (ADR 0052).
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
"#;

/// Output formats a derivative URL may request, by file extension.
const VARIANT_FORMATS: [(&str, &str); 4] = [
    ("webp", "webp"),
    ("jpg", "jpeg"),
    ("jpeg", "jpeg"),
    ("png", "png"),
];

/// Originals on the local filesystem under `root/originals/{id}.{ext}`,
/// with derivatives from an embedded Murklet (ADR 0048, ADR 0052).
#[derive(Clone)]
pub struct MediaStore {
    root: PathBuf,
    max_bytes: usize,
    derivatives: Option<Derivatives>,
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
            .finish()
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
                quoted.push_str(&format!("\\u{:04X}", u32::from(character)));
            }
            character => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

impl MediaStore {
    pub fn new(root: impl Into<PathBuf>, max_bytes: usize) -> Self {
        Self {
            root: root.into(),
            max_bytes,
            derivatives: None,
        }
    }

    /// Enables image derivatives through an embedded Murklet. `presets` is
    /// TOML with `[presets.<name>]` tables, validated by Murklet. Variants
    /// are cached under `root/cache`.
    pub fn with_derivatives(mut self, presets: &str) -> Result<Self, String> {
        std::fs::create_dir_all(self.root.join("originals"))
            .map_err(|error| format!("cannot create the media originals directory: {error}"))?;
        // ponytail: one hour like originals, so unpublishing takes effect
        // within that time; versioned URLs would allow immutable caching.
        let config = format!(
            "[server]\ncache_control = \"public, max-age=3600\"\nmetrics_enabled = false\n\n[cache]\ndir = {}\n\n[limits]\nmax_input_bytes = {}\n\n[origins.local]\nenabled = true\nroot = {}\n\n{presets}\n",
            toml_string(&self.root.join("cache").to_string_lossy()),
            self.max_bytes,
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
    pub fn preset_names(&self) -> &[String] {
        self.derivatives
            .as_ref()
            .map_or(&[], |derivatives| &derivatives.presets)
    }

    /// Serves a derivative of a raster original through Murklet. `None`
    /// means there is no such variant: derivatives are off, the original is
    /// not a raster image, or the preset or format is unknown.
    pub async fn variant(
        &self,
        id: &str,
        kind: MediaKind,
        preset: &str,
        extension: &str,
        focal_point: Option<(f64, f64)>,
        headers: &axum::http::HeaderMap,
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
        let mut query = format!(
            "url=originals/{id}.{}&preset={preset}&f={format}",
            kind.extension
        );
        if let Some((x, y)) = focal_point {
            // Murklet accepts at most three decimal places.
            query.push_str(&format!(
                "&gravity=fp:{:.3}:{:.3}",
                x.clamp(0.0, 1.0),
                y.clamp(0.0, 1.0)
            ));
        }
        Some(derivatives.murklet.load(&query, headers).await)
    }

    /// Drops cached variants of an original.
    pub async fn purge(&self, id: &str, kind: MediaKind) -> Result<(), String> {
        let Some(derivatives) = &self.derivatives else {
            return Ok(());
        };
        derivatives
            .murklet
            .purge(&format!("originals/{id}.{}", kind.extension))
            .await
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    /// Starts Murklet's cache eviction sweep when it is configured.
    pub fn spawn_eviction_sweep(&self) -> Option<tokio::task::JoinHandle<()>> {
        self.derivatives
            .as_ref()
            .and_then(|derivatives| derivatives.murklet.spawn_eviction_sweep())
    }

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
    /// sees a partial original.
    pub async fn write(&self, id: &str, kind: MediaKind, bytes: &[u8]) -> io::Result<()> {
        let path = self.path(id, kind).ok_or_else(invalid_id)?;
        let directory = path.parent().unwrap_or(Path::new("."));
        tokio::fs::create_dir_all(directory).await?;
        let temporary = directory.join(format!(".{id}.{}.partial", kind.extension));
        tokio::fs::write(&temporary, bytes).await?;
        if let Err(error) = tokio::fs::rename(&temporary, &path).await {
            let _ = tokio::fs::remove_file(&temporary).await;
            return Err(error);
        }
        Ok(())
    }

    pub async fn read(&self, id: &str, kind: MediaKind) -> io::Result<Vec<u8>> {
        tokio::fs::read(self.path(id, kind).ok_or_else(invalid_id)?).await
    }

    pub async fn remove(&self, id: &str, kind: MediaKind) -> io::Result<()> {
        match tokio::fs::remove_file(self.path(id, kind).ok_or_else(invalid_id)?).await {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

fn invalid_id() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "invalid media record ID")
}

#[cfg(test)]
mod tests {
    use super::*;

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
            b"GIF8",
        ] {
            assert_eq!(MediaKind::sniff(rejected), None, "{rejected:?}");
        }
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
        assert_eq!(store.read("ab12", kind).await.unwrap(), b"data");
        assert!(store.write("../x", kind, b"data").await.is_err());
        store.remove("ab12", kind).await.unwrap();
        store.remove("ab12", kind).await.unwrap();
        assert!(store.read("ab12", kind).await.is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
