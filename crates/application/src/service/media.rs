//! Media upload, variant rendering and original delivery.

use crate::{
    media, record_write_error, upload_error, ApplicationError, AuditEvent, ContentService,
    MediaKind, MediaOriginal, MediaOriginalHandle, MediaStore, Record, SearchScope, StorageError,
    MEDIA_TYPE,
};

impl ContentService {
    /// Stores an uploaded original and publishes its media record (ADR 0049).
    ///
    /// # Errors
    ///
    /// Fails if the file is empty, too large, of an unsupported type or rejected by the scanner, or if storing the file or record fails.
    pub async fn upload_media(
        &self,
        filename: &str,
        bytes: &[u8],
    ) -> Result<Record, ApplicationError> {
        self.upload_media_in(None, filename, bytes).await
    }

    /// Stores an upload in a logical folder (ADR 0086 follow-up).
    ///
    /// # Errors
    ///
    /// Fails if the file is empty, too large, of an unsupported type or rejected by the scanner, or if storing the file or record fails.
    pub async fn upload_media_in(
        &self,
        folder: Option<&str>,
        filename: &str,
        bytes: &[u8],
    ) -> Result<Record, ApplicationError> {
        self.upload_media_checked(folder, filename, bytes, false)
            .await
    }

    /// Stores an upload. With `images_only`, a file that is not an image is refused before
    /// anything is stored: no record and no original, not even a trashed one.
    ///
    /// # Errors
    ///
    /// Fails if the file is empty, too large, of an unsupported type or rejected by the scanner, or if storing the file or record fails.
    pub async fn upload_media_checked(
        &self,
        folder: Option<&str>,
        filename: &str,
        bytes: &[u8],
        images_only: bool,
    ) -> Result<Record, ApplicationError> {
        if folder.is_some_and(|folder| !schema::is_valid_folder(folder)) {
            return Err(upload_error(
                "Folders use up to three lowercase segments of letters, digits, '-' or '_', separated by '/'."
                    .to_string(),
            ));
        }
        let (store, kind) = self.check_upload(bytes, images_only).await?;
        let facts = file_facts(filename, kind, bytes);
        let filename = facts["filename"].as_str().unwrap_or_default();
        let title = filename
            .rsplit_once('.')
            .map_or(filename, |(stem, _)| stem)
            .trim();
        let title = if title.is_empty() { filename } else { title };
        let mut data = facts.clone();
        data["title"] = title.into();
        if let Some(folder) = folder {
            data["folder"] = folder.into();
        }
        let record = self
            .insert_draft(MEDIA_TYPE, data, None, None, None, None)
            .await?;
        if let Err(error) = store.write(&record.id, kind, bytes).await {
            // Without its original the record is useless; remove it again.
            let _ = self.repository.delete(&record.id).await;
            return Err(ApplicationError::Storage(StorageError::from(error)));
        }
        let outbox = self.outbox(schema::WebhookEvent::RecordPublished, &record)?;
        self.repository
            .publish_record(storage::PublishRecordCommand {
                id: &record.id,
                expected_revision: Some(record.revision),
                references: Vec::new(),
                claims: None,
                outbox,
                require_approval: false,
                audit: None,
                idempotency: None,
            })
            .await
            .map_err(record_write_error)?;
        self.index_record(&record, SearchScope::Published).await;
        Ok(record)
    }

    /// Every check a file passes before anything is stored.
    async fn check_upload(
        &self,
        bytes: &[u8],
        images_only: bool,
    ) -> Result<(&MediaStore, MediaKind), ApplicationError> {
        let store = self.media.as_ref().ok_or_else(|| {
            upload_error("Media uploads are not configured on this server.".to_string())
        })?;
        if bytes.is_empty() {
            return Err(upload_error("Choose a file to upload.".to_string()));
        }
        if bytes.len() > store.max_bytes() {
            return Err(upload_error(format!(
                "The file is larger than the {} MiB limit.",
                store.max_bytes() / (1024 * 1024)
            )));
        }
        let kind = MediaKind::sniff(bytes).ok_or_else(|| {
            upload_error("This file type is not accepted. Upload an image, PDF, Word, Excel, PowerPoint, CSV or plain text file.".to_string())
        })?;
        if images_only && !kind.mime.starts_with("image/") {
            return Err(upload_error(
                "Choose an image file (JPEG, PNG, GIF, WebP, AVIF or SVG).".to_string(),
            ));
        }
        // Refuse decompression bombs before anything is decoded or stored: the header
        // states the pixel count, and a huge canvas exhausts memory on every crop.
        // A raster whose header cannot be read has no size to check, so it is refused rather
        // than stored unchecked.
        let dimensions = media::dimensions(kind, bytes);
        if kind.is_raster() && dimensions.is_none() {
            return Err(upload_error(
                "The image header could not be read, so its size cannot be checked. Upload a valid image.".to_string(),
            ));
        }
        if let Some((width, height)) = dimensions {
            if width.saturating_mul(height) > media::MAX_IMAGE_PIXELS {
                return Err(upload_error(format!(
                    "The image is too large to process ({width} x {height} pixels; the limit is {} megapixels).",
                    media::MAX_IMAGE_PIXELS / 1_000_000
                )));
            }
        }
        // Scan before anything is stored: an unreachable scanner refuses the upload.
        if let Some(scanner) = store.scanner() {
            scanner.scan(bytes).await.map_err(|error| {
                upload_error(match error {
                    crate::media::ScanError::Infected => {
                        "The file was refused by the malware scanner.".to_string()
                    }
                    crate::media::ScanError::Unavailable => {
                        "Malware scanning is unavailable. Try again later.".to_string()
                    }
                })
            })?;
        }
        Ok((store, kind))
    }

    /// Replaces the file of a media record with one of the same type (ADR 0098). Only the draft
    /// changes: the published file stays until the record is published.
    ///
    /// # Errors
    ///
    /// Fails if the record is not a media item, the file is refused as for an upload or is of
    /// another type, the revision is stale, or storing the file or record fails.
    pub async fn replace_media_file(
        &self,
        id: &str,
        filename: &str,
        bytes: &[u8],
        expected_revision: Option<i64>,
        audit: &AuditEvent,
    ) -> Result<Record, ApplicationError> {
        let current = self
            .preview(id)
            .await?
            .filter(|record| record.record_type == MEDIA_TYPE)
            .ok_or_else(|| {
                ApplicationError::NotFound(format!("media item '{id}' was not found"))
            })?;
        let (store, kind) = self.check_upload(bytes, false).await?;
        // The public address ends in the extension, so another type would break links.
        let stored = current.data["mime"].as_str().unwrap_or_default();
        if stored != kind.mime {
            return Err(upload_error(format!(
                "Replace this file with one of the same type ({stored})."
            )));
        }
        // ponytail: a refused update (stale revision) leaves this file until the record is purged.
        store
            .write_version(id, kind, bytes)
            .await
            .map_err(|error| ApplicationError::Storage(StorageError::from(error)))?;
        let facts = file_facts(filename, kind, bytes);
        self.update_draft_with_file(id, current.data, &facts, expected_revision, audit)
            .await
    }

    /// A preset derivative of a media record's image, through Murklet
    /// (ADR 0052). `None` when the record, preset or format does not exist;
    /// with `published_only`, also while the record is unpublished.
    ///
    /// # Errors
    ///
    /// Fails if the record cannot be read or the image cannot be processed.
    pub async fn media_variant(
        &self,
        id: &str,
        preset: &str,
        extension: &str,
        published_only: bool,
        headers: &axum::http::HeaderMap,
    ) -> Result<Option<axum::response::Response>, ApplicationError> {
        let Some(store) = &self.media else {
            return Ok(None);
        };
        let record = if published_only {
            self.public_record(id).await?
        } else {
            self.preview(id).await?
        };
        let Some(record) = record.filter(|record| record.record_type == MEDIA_TYPE) else {
            return Ok(None);
        };
        let Some(kind) = record.data["mime"].as_str().and_then(MediaKind::from_mime) else {
            return Ok(None);
        };
        let framing = media::Framing::from_data(&record.data);
        Ok(store
            .variant(
                &record.id,
                kind,
                preset,
                extension,
                framing,
                headers,
                record.data["sha256"].as_str(),
            )
            .await)
    }

    /// The stored original for a media record; with `published_only`, only
    /// while the record is published.
    ///
    /// # Errors
    ///
    /// Fails if the record lookup or reading the original fails.
    pub async fn media_original(
        &self,
        id: &str,
        published_only: bool,
    ) -> Result<Option<MediaOriginal>, ApplicationError> {
        let Some(store) = &self.media else {
            return Ok(None);
        };
        let record = if published_only {
            self.public_record(id).await?
        } else {
            self.preview(id).await?
        };
        let Some(record) = record.filter(|record| record.record_type == MEDIA_TYPE) else {
            return Ok(None);
        };
        let Some(kind) = record.data["mime"].as_str().and_then(MediaKind::from_mime) else {
            return Ok(None);
        };
        match store
            .read(&record.id, kind, record.data["sha256"].as_str())
            .await
        {
            Ok(bytes) => Ok(Some(MediaOriginal {
                bytes,
                kind,
                filename: record.data["filename"]
                    .as_str()
                    .unwrap_or("upload")
                    .to_string(),
            })),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(ApplicationError::Storage(StorageError::from(error))),
        }
    }

    /// Metadata and local path for streaming a media original with `ETag` and
    /// `Range` support without loading the file into memory.
    ///
    /// # Errors
    ///
    /// Fails if the record lookup or reading the original fails.
    pub async fn media_original_handle(
        &self,
        id: &str,
        published_only: bool,
    ) -> Result<Option<MediaOriginalHandle>, ApplicationError> {
        let Some(store) = &self.media else {
            return Ok(None);
        };
        let record = if published_only {
            self.public_record(id).await?
        } else {
            self.preview(id).await?
        };
        let Some(record) = record.filter(|record| record.record_type == MEDIA_TYPE) else {
            return Ok(None);
        };
        let Some(kind) = record.data["mime"].as_str().and_then(MediaKind::from_mime) else {
            return Ok(None);
        };
        let sha256 = record.data["sha256"].as_str();
        match store.locate(&record.id, kind, sha256).await {
            Ok((path, size)) => {
                let etag = match sha256.filter(|s| !s.is_empty()) {
                    Some(sha) => format!("\"{sha}\""),
                    None => format!("\"{}-{}-{size}\"", record.id, record.revision),
                };
                Ok(Some(MediaOriginalHandle {
                    path,
                    size,
                    etag,
                    kind,
                    filename: record.data["filename"]
                        .as_str()
                        .unwrap_or("upload")
                        .to_string(),
                }))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(ApplicationError::Storage(StorageError::from(error))),
        }
    }
}

/// The fields only an upload sets (ADR 0049).
fn file_facts(filename: &str, kind: MediaKind, bytes: &[u8]) -> serde_json::Value {
    let mut facts = serde_json::json!({
        "filename": media::clean_filename(filename),
        "mime": kind.mime,
        "bytes": bytes.len(),
        // The checksum lets a later read refuse an original whose content has changed.
        "sha256": crate::s3::sha256_hex(bytes),
    });
    if let Some((width, height)) = media::dimensions(kind, bytes) {
        facts["width"] = width.into();
        facts["height"] = height.into();
    }
    facts
}
