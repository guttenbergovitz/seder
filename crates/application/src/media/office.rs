//! Recognition of Office packages (DOCX, XLSX, PPTX) for uploads (ADR 0086).
//!
//! Only the central directory and one small part, `[Content_Types].xml`, are
//! read. Nothing is extracted, so a hostile package cannot write to disk.

use std::{collections::HashSet, io::Cursor, io::Read};

use zip::ZipArchive;

/// Limits on what a package may declare in its central directory.
#[derive(Clone, Copy)]
pub(super) struct Limits {
    /// Entries a package may hold. Real Office files stay far below this.
    pub entries: usize,
    /// Declared uncompressed bytes across all entries.
    pub uncompressed: u64,
    /// Uncompressed bytes per compressed byte, per entry.
    pub ratio: u64,
}

pub(super) const LIMITS: Limits = Limits {
    entries: 10_000,
    uncompressed: 200 * 1024 * 1024,
    ratio: 100,
};
/// Bytes of `[Content_Types].xml` read, whatever the entry claims.
const MAX_CONTENT_TYPES: u64 = 64 * 1024;

/// Recognised package kinds, with their MIME type.
pub(super) fn inspect(bytes: &[u8]) -> Option<&'static str> {
    inspect_with(bytes, LIMITS)
}

pub(super) fn inspect_with(bytes: &[u8], limits: Limits) -> Option<&'static str> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).ok()?;
    // The reader keeps one entry per name, so a duplicated name is invisible to it. The
    // directory's own count shows whether it declares more entries than the reader sees.
    if declared_entries(bytes)? != archive.len() {
        return None;
    }
    if archive.len() > limits.entries {
        return None;
    }
    let mut total: u64 = 0;
    let mut names = HashSet::new();
    for index in 0..archive.len() {
        let entry = archive.by_index(index).ok()?;
        if entry.encrypted() {
            return None;
        }
        let (size, compressed) = (entry.size(), entry.compressed_size());
        if size > 0 && (compressed == 0 || size > compressed.saturating_mul(limits.ratio)) {
            return None;
        }
        total = total.checked_add(size)?;
        if total > limits.uncompressed {
            return None;
        }
        let name = entry.name().ok()?.into_owned();
        // Macros in any Office flavour: the VBA project part, whatever its case.
        if name.to_ascii_lowercase().ends_with("vbaproject.bin") {
            return None;
        }
        names.insert(name);
    }

    let content_types = read_content_types(&mut archive)?;
    // Macro-enabled main parts declare their own content types.
    if content_types.to_ascii_lowercase().contains("macroenabled") {
        return None;
    }
    let candidates = [
        (
            "word/document.xml",
            "wordprocessingml.document.main+xml",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        ),
        (
            "xl/workbook.xml",
            "spreadsheetml.sheet.main+xml",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        ),
        (
            "ppt/presentation.xml",
            "presentationml.presentation.main+xml",
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        ),
    ];
    candidates
        .into_iter()
        .find(|(part, content_type, _)| {
            names.contains(*part) && content_types.contains(content_type)
        })
        .map(|(_, _, mime)| mime)
}

/// The entry count the end-of-central-directory record declares. `None` when the record
/// is missing or uses ZIP64, which Office packages in this size range do not need.
fn declared_entries(bytes: &[u8]) -> Option<usize> {
    const SIGNATURE: &[u8] = b"PK\x05\x06";
    // The record sits in the last 22 bytes plus a comment of at most 65535 bytes.
    let window_start = bytes.len().saturating_sub(22 + 65_535);
    let window = &bytes[window_start..];
    let at = window
        .windows(SIGNATURE.len())
        .rposition(|w| w == SIGNATURE)?;
    let count = u16::from_le_bytes([*window.get(at + 10)?, *window.get(at + 11)?]);
    (count != u16::MAX).then_some(usize::from(count))
}

fn read_content_types<R: std::io::Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
) -> Option<String> {
    let entry = archive.by_name("[Content_Types].xml").ok()?;
    let mut text = String::new();
    entry
        .take(MAX_CONTENT_TYPES)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

    use super::*;

    const DOCX_TYPES: &str = "<Types><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/></Types>";

    /// Builds a package in memory. `deflate` writes compressed entries.
    fn package(entries: &[(&str, &[u8])], deflate: bool) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        let method = if deflate {
            CompressionMethod::Deflated
        } else {
            CompressionMethod::Stored
        };
        for (name, body) in entries {
            writer
                .start_file(
                    *name,
                    SimpleFileOptions::default().compression_method(method),
                )
                .unwrap();
            writer.write_all(body).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn docx(extra: &[(&str, &[u8])]) -> Vec<u8> {
        let mut entries: Vec<(&str, &[u8])> = vec![
            ("[Content_Types].xml", DOCX_TYPES.as_bytes()),
            ("word/document.xml", b"<w:document/>"),
        ];
        entries.extend_from_slice(extra);
        package(&entries, true)
    }

    #[test]
    fn recognises_a_minimal_docx() {
        assert_eq!(
            inspect(&docx(&[])),
            Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document")
        );
    }

    #[test]
    fn recognises_xlsx_and_pptx_by_their_main_part() {
        let xlsx = package(
            &[
                (
                    "[Content_Types].xml",
                    b"<Override ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>",
                ),
                ("xl/workbook.xml", b"<workbook/>"),
            ],
            true,
        );
        assert_eq!(
            inspect(&xlsx),
            Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet")
        );
        let pptx = package(
            &[
                (
                    "[Content_Types].xml",
                    b"<Override ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml\"/>",
                ),
                ("ppt/presentation.xml", b"<p:presentation/>"),
            ],
            true,
        );
        assert_eq!(
            inspect(&pptx),
            Some("application/vnd.openxmlformats-officedocument.presentationml.presentation")
        );
    }

    #[test]
    fn refuses_macro_projects_in_any_flavour() {
        assert_eq!(inspect(&docx(&[("word/vbaProject.bin", b"macro")])), None);
        let macro_enabled = package(
            &[
                (
                    "[Content_Types].xml",
                    b"<Override ContentType=\"application/vnd.ms-word.document.macroEnabled.main+xml\"/><Override ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/>",
                ),
                ("word/document.xml", b"<w:document/>"),
            ],
            true,
        );
        assert_eq!(inspect(&macro_enabled), None);
    }

    #[test]
    fn requires_the_main_part_and_its_content_type() {
        let without_part = package(&[("[Content_Types].xml", DOCX_TYPES.as_bytes())], true);
        assert_eq!(inspect(&without_part), None);
        let without_type = package(
            &[
                ("[Content_Types].xml", b"<Types/>"),
                ("word/document.xml", b"<w:document/>"),
            ],
            true,
        );
        assert_eq!(inspect(&without_type), None);
        assert_eq!(inspect(b"PK\x03\x04 not really a zip"), None);
    }

    #[test]
    fn refuses_a_compression_bomb_by_its_ratio() {
        // Ten MiB of zeros compresses to a few kilobytes: ratio far above 100.
        let zeros = vec![0u8; 10 * 1024 * 1024];
        let bomb = package(
            &[
                ("[Content_Types].xml", DOCX_TYPES.as_bytes()),
                ("word/document.xml", &zeros),
            ],
            true,
        );
        assert!(
            bomb.len() < 100 * 1024,
            "fixture should be small: {}",
            bomb.len()
        );
        assert_eq!(inspect(&bomb), None);
    }

    #[test]
    fn refuses_too_many_entries_and_too_much_declared_data() {
        let entries: Vec<(String, Vec<u8>)> = (0..50)
            .map(|index| (format!("filler/{index}.txt"), b"x".to_vec()))
            .collect();
        let refs: Vec<(&str, &[u8])> = entries
            .iter()
            .map(|(name, body)| (name.as_str(), body.as_slice()))
            .collect();
        let mut crowded = docx(&refs);
        assert!(inspect_with(
            &crowded,
            Limits {
                entries: 10,
                ..LIMITS
            }
        )
        .is_none());
        assert!(inspect_with(&crowded, LIMITS).is_some());

        crowded = docx(&[("data.bin", &[7u8; 4096][..])]);
        let total_too_small = Limits {
            uncompressed: 1024,
            ..LIMITS
        };
        assert!(inspect_with(&crowded, total_too_small).is_none());
    }

    #[test]
    fn vba_project_is_refused_whatever_its_case() {
        assert_eq!(inspect(&docx(&[("word/VBAProject.bin", b"macro")])), None);
        assert_eq!(inspect(&docx(&[("word/VbaProject.BIN", b"macro")])), None);
    }

    #[test]
    fn macro_enabled_content_types_are_refused_whatever_its_case() {
        let shouting = package(
            &[
                (
                    "[Content_Types].xml",
                    b"<Override ContentType=\"application/vnd.ms-word.document.MACROENABLED.main+xml\"/>",
                ),
                ("word/document.xml", b"<w:document/>"),
            ],
            true,
        );
        assert_eq!(inspect(&shouting), None);
    }

    #[test]
    fn duplicate_entry_names_are_refused() {
        // Two entries with one name: which one a reader uses is ambiguous, so refuse.
        // The writer refuses duplicate names, so build two same-length names and rename the
        // second one to the first in the raw bytes, both in the local header and the directory.
        let mut duplicated = docx(&[("word/documenX.xml", b"<w:document>second</w:document>")]);
        let needle = b"word/documenX.xml";
        let mut at = 0;
        while let Some(found) = duplicated[at..]
            .windows(needle.len())
            .position(|w| w == needle)
        {
            let start = at + found;
            duplicated[start..start + needle.len()].copy_from_slice(b"word/document.xml");
            at = start + needle.len();
        }
        assert_eq!(inspect(&duplicated), None);
    }

    #[test]
    fn stored_entries_pass_the_ratio_rule() {
        let stored = package(
            &[
                ("[Content_Types].xml", DOCX_TYPES.as_bytes()),
                ("word/document.xml", b"<w:document/>"),
            ],
            false,
        );
        assert!(inspect(&stored).is_some());
    }
}
