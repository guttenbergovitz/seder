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
/// Bytes of `[Content_Types].xml` or any `.rels` part read, whatever the entry claims.
const MAX_CONTENT_TYPES: u64 = 64 * 1024;
/// Aggregate budget across all `.rels` parts in one Office package (`seder-k9s.6`).
const MAX_TOTAL_RELS_BYTES: u64 = 512 * 1024;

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
    let mut rels_parts: Vec<String> = Vec::new();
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
        let lower = name.to_ascii_lowercase();
        // Macros in any Office flavour: the VBA project part, whatever its case.
        if lower.ends_with("vbaproject.bin") {
            return None;
        }
        // Embedded OLE binaries and ActiveX controls (`seder-k9s.6`): refused by product policy
        // so uploaded Office attachments cannot carry embedded executable or OLE payloads.
        #[expect(
            clippy::case_sensitive_file_extension_comparisons,
            reason = "`lower` is already lower-cased, and `_rels/.rels` has no `Path` extension"
        )]
        let (embedded, rels) = (
            lower.contains("/embeddings/")
                || lower.starts_with("embeddings/")
                || lower.contains("/activex/")
                || lower.starts_with("activex/")
                || (lower.ends_with(".bin")
                    && (lower.contains("oleobject") || lower.contains("activex"))),
            lower.ends_with(".rels"),
        );
        if embedded {
            return None;
        }
        if rels {
            rels_parts.push(name.clone());
        }
        names.insert(name);
    }

    // Refuse external relationships other than plain clickable web hyperlinks (`seder-k9s.6`):
    // external templates (`attachedTemplate`), external frames, OLE links, and remote images
    // auto-fetch when opened and are rejected by policy.
    let mut rels_read: u64 = 0;
    for rel_name in &rels_parts {
        let entry = archive.by_name(rel_name).ok()?;
        let mut text = String::new();
        let n = entry
            .take(MAX_CONTENT_TYPES)
            .read_to_string(&mut text)
            .ok()? as u64;
        rels_read = rels_read.saturating_add(n);
        if rels_read > MAX_TOTAL_RELS_BYTES {
            return None;
        }
        if has_forbidden_external_relationship(&text) {
            return None;
        }
    }

    let content_types = read_content_types(&mut archive)?;
    // Refuse DTD/entity declarations in `[Content_Types].xml` and decode XML character
    // references before checking content types so `macro&#69;nabled` cannot slip past.
    let raw_lower = content_types.to_ascii_lowercase();
    if raw_lower.contains("<!doctype") || raw_lower.contains("<!entity") {
        return None;
    }
    let decoded_types = decode_xml_entities(&content_types);
    // Macro-enabled main parts declare their own content types.
    if decoded_types.to_ascii_lowercase().contains("macroenabled") {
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
            names.contains(*part) && decoded_types.contains(content_type)
        })
        .map(|(_, _, mime)| mime)
}

/// Decodes XML numeric character references (`&#69;`, `&#x45;`) and standard built-in
/// entities so obfuscated content-type attributes are normalised before inspection.
fn decode_xml_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if let Some(rel_semi) = input[i + 1..].find(';') {
                if rel_semi <= 16 {
                    let entity = &input[i + 1..i + 1 + rel_semi];
                    let decoded = match entity {
                        "amp" => Some('&'),
                        "lt" => Some('<'),
                        "gt" => Some('>'),
                        "quot" => Some('"'),
                        "apos" => Some('\''),
                        _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                            u32::from_str_radix(&entity[2..], 16)
                                .ok()
                                .and_then(char::from_u32)
                        }
                        _ if entity.starts_with('#') => {
                            entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                        }
                        _ => None,
                    };
                    if let Some(ch) = decoded {
                        out.push(ch);
                        i += 2 + rel_semi;
                        continue;
                    }
                }
            }
        }
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// The entry count the end-of-central-directory record (or ZIP64 EOCD) declares.
///
/// Validates the EOCD comment length against the exact trailing byte count so a forged
/// `PK\x05\x06` signature placed inside a ZIP comment cannot spoof the entry count.
fn declared_entries(bytes: &[u8]) -> Option<usize> {
    const EOCD_SIG: &[u8] = b"PK\x05\x06";
    const ZIP64_LOCATOR_SIG: &[u8] = b"PK\x06\x07";
    const ZIP64_EOCD_SIG: &[u8] = b"PK\x06\x06";

    // The EOCD sits in the last 22 bytes plus a comment of at most 65,535 bytes.
    let window_start = bytes.len().saturating_sub(22 + 65_535);
    let window = &bytes[window_start..];
    let mut pos = window.len().checked_sub(22)?;
    loop {
        if &window[pos..pos + 4] == EOCD_SIG {
            let comment_len = usize::from(u16::from_le_bytes([window[pos + 20], window[pos + 21]]));
            if pos + 22 + comment_len == window.len() {
                let count = u16::from_le_bytes([window[pos + 10], window[pos + 11]]);
                if count != u16::MAX {
                    return Some(usize::from(count));
                }
                // ZIP64: read the 20-byte ZIP64 EOCD locator immediately preceding EOCD.
                let eocd_abs = window_start + pos;
                let locator_start = eocd_abs.checked_sub(20)?;
                if bytes.get(locator_start..locator_start + 4)? != ZIP64_LOCATOR_SIG {
                    return None;
                }
                let zip64_offset = u64::from_le_bytes(
                    bytes
                        .get(locator_start + 8..locator_start + 16)?
                        .try_into()
                        .ok()?,
                );
                let zip64_start = usize::try_from(zip64_offset).ok()?;
                if bytes.get(zip64_start..zip64_start + 4)? != ZIP64_EOCD_SIG {
                    return None;
                }
                let total_entries = u64::from_le_bytes(
                    bytes
                        .get(zip64_start + 32..zip64_start + 40)?
                        .try_into()
                        .ok()?,
                );
                return usize::try_from(total_entries).ok();
            }
        }
        if pos == 0 {
            return None;
        }
        pos -= 1;
    }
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

/// Returns `true` when an OOXML `.rels` document contains a DTD/entity declaration or any
/// `<Relationship ... TargetMode="External">` whose `Type` is not a plain clickable hyperlink.
fn has_forbidden_external_relationship(raw_xml: &str) -> bool {
    let raw_lower = raw_xml.to_ascii_lowercase();
    if raw_lower.contains("<!doctype") || raw_lower.contains("<!entity") {
        return true;
    }
    let decoded = decode_xml_entities(raw_xml);
    let lower = decoded.to_ascii_lowercase();
    let mut cursor = lower.as_str();
    while let Some(pos) = cursor.find("<relationship") {
        cursor = &cursor[pos + "<relationship".len()..];
        let Some(end) = cursor.find('>') else {
            return true;
        };
        let attrs = &cursor[..end];
        let is_external =
            attrs.contains("targetmode=\"external\"") || attrs.contains("targetmode='external'");
        if is_external {
            let is_hyperlink = attrs.contains("/relationships/hyperlink\"")
                || attrs.contains("/relationships/hyperlink'");
            if !is_hyperlink {
                return true;
            }
        }
        cursor = &cursor[end + 1..];
    }
    false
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

    #[test]
    fn macro_enabled_xml_entities_and_doctype_are_refused() {
        let dec_entity = package(
            &[
                (
                    "[Content_Types].xml",
                    b"<Types><Override ContentType=\"application/vnd.ms-word.document.macro&#69;nabled.main+xml\"/><Override ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/></Types>",
                ),
                ("word/document.xml", b"<w:document/>"),
            ],
            true,
        );
        assert_eq!(inspect(&dec_entity), None);

        let hex_entity = package(
            &[
                (
                    "[Content_Types].xml",
                    b"<Types><Override ContentType=\"application/vnd.ms-word.document.macro&#x45;nabled.main+xml\"/><Override ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/></Types>",
                ),
                ("word/document.xml", b"<w:document/>"),
            ],
            true,
        );
        assert_eq!(inspect(&hex_entity), None);

        let doctype = package(
            &[
                (
                    "[Content_Types].xml",
                    b"<!DOCTYPE Types [<!ENTITY e \"macroEnabled\">]><Types><Override ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/></Types>",
                ),
                ("word/document.xml", b"<w:document/>"),
            ],
            true,
        );
        assert_eq!(inspect(&doctype), None);
    }

    #[test]
    fn zip_comment_with_fake_eocd_cannot_hide_duplicate_entries() {
        // Build a valid 3-entry archive, duplicate an entry name so zip sees 2 entries,
        // and append a ZIP archive comment containing a forged PK\x05\x06 claiming 2 entries.
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, body) in [
            ("[Content_Types].xml", DOCX_TYPES.as_bytes()),
            ("word/document.xml", b"<w:document/>".as_slice()),
            (
                "word/documenX.xml",
                b"<w:document>evil</w:document>".as_slice(),
            ),
        ] {
            writer.start_file(name, opts).unwrap();
            writer.write_all(body).unwrap();
        }
        // Forged EOCD claiming 2 total entries (matching deduplicated archive.len()).
        let mut fake_eocd = [0u8; 22];
        fake_eocd[0..4].copy_from_slice(b"PK\x05\x06");
        fake_eocd[8..10].copy_from_slice(&2u16.to_le_bytes());
        fake_eocd[10..12].copy_from_slice(&2u16.to_le_bytes());
        writer
            .set_raw_comment(fake_eocd.to_vec().into_boxed_slice())
            .unwrap();
        let mut bytes = writer.finish().unwrap().into_inner();

        let needle = b"word/documenX.xml";
        let mut at = 0;
        while let Some(found) = bytes[at..].windows(needle.len()).position(|w| w == needle) {
            let start = at + found;
            bytes[start..start + needle.len()].copy_from_slice(b"word/document.xml");
            at = start + needle.len();
        }
        assert_eq!(
            inspect(&bytes),
            None,
            "forged EOCD inside ZIP comment must not bypass duplicate entry detection"
        );
    }

    #[test]
    fn zip64_office_package_is_accepted() {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        let opts = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .large_file(true);
        writer.start_file("[Content_Types].xml", opts).unwrap();
        writer.write_all(DOCX_TYPES.as_bytes()).unwrap();
        writer.start_file("word/document.xml", opts).unwrap();
        writer.write_all(b"<w:document/>").unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        assert_eq!(
            inspect(&bytes),
            Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document")
        );
    }

    #[test]
    fn refuses_external_templates_and_ole_parts_but_allows_plain_hyperlinks() {
        // External attachedTemplate relationship must be refused (`seder-k9s.6`).
        let external_template = docx(&[(
            "word/_rels/settings.xml.rels",
            br#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/attachedTemplate" Target="https://evil.example/payload.dotm" TargetMode="External"/></Relationships>"#,
        )]);
        assert_eq!(inspect(&external_template), None);

        // Entity-obfuscated TargetMode="External" must also be refused.
        let obfuscated_external = docx(&[(
            "word/_rels/settings.xml.rels",
            br#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/attachedTemplate" Target="https://evil.example/payload.dotm" TargetMode="&#69;xternal"/></Relationships>"#,
        )]);
        assert_eq!(inspect(&obfuscated_external), None);

        // Embedded OLE binary part must be refused.
        let ole_pkg = docx(&[("word/embeddings/oleObject1.bin", b"\xd0\xcf\x11\xe0")]);
        assert_eq!(inspect(&ole_pkg), None);

        // ActiveX part must be refused.
        let activex_pkg = docx(&[("word/activeX/activeX1.xml", b"<ax/>")]);
        assert_eq!(inspect(&activex_pkg), None);

        // Ordinary clickable web hyperlinks remain allowed.
        let hyperlink_pkg = docx(&[(
            "word/_rels/document.xml.rels",
            br#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.org" TargetMode="External"/></Relationships>"#,
        )]);
        assert_eq!(
            inspect(&hyperlink_pkg),
            Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document")
        );
    }
}
