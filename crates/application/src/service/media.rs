//! Media upload, variant rendering and original delivery.

use crate::{
    media, record_write_error, upload_error, ApplicationError, ContentService, MediaKind,
    MediaOriginal, MediaOriginalHandle, Record, SearchScope, StorageError, MEDIA_TYPE,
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
        let filename = media::clean_filename(filename);
        let title = filename
            .rsplit_once('.')
            .map_or(filename.as_str(), |(stem, _)| stem)
            .trim();
        let mut data = serde_json::json!({
            "title": if title.is_empty() { filename.as_str() } else { title },
            "filename": filename,
            "mime": kind.mime,
            "bytes": bytes.len(),
        });
        if let Some((width, height)) = media::dimensions(kind, bytes) {
            data["width"] = width.into();
            data["height"] = height.into();
        }
        if let Some(folder) = folder {
            data["folder"] = folder.into();
        }
        // The checksum lets a later read refuse an original whose content has changed.
        data["sha256"] = crate::s3::sha256_hex(bytes).into();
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
