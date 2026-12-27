use super::*;
use serde_json::json;
use storage::{
    ContentRepository, MigrationAndMetaRepository, RoleRepository, SearchRepository,
    WebhookAndFormRepository,
};

#[tokio::test]
async fn filtered_choices_are_rechecked_on_scheduled_release_and_restoration() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  authors:
    name: Authors
    singular_name: Author
    fields:
      active: {type: boolean}
  articles:
    name: Articles
    singular_name: Article
    fields:
      reviewer: {type: relation, to: authors, filter: {active: true}}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let target = service
        .create_draft("authors", json!({"active": true}))
        .await
        .unwrap();
    let data = json!({"reviewer": target.id});
    let published = service
        .create_draft("articles", data.clone())
        .await
        .unwrap();
    service.publish_snapshot(&published).await.unwrap();
    service
        .update_draft(&published.id, json!({}))
        .await
        .unwrap();
    let pending = service.create_draft("articles", data).await.unwrap();
    service
        .change_schedule(
            &pending.id,
            ScheduleChange {
                version: 0,
                revision: pending.revision,
                publish_at: Some(200),
                unpublish_at: None,
            },
            100,
        )
        .await
        .unwrap();

    service
        .update_draft(&target.id, json!({"active": false}))
        .await
        .unwrap();
    service.apply_due_schedules(200).await.unwrap();
    assert!(service.public_record(&pending.id).await.unwrap().is_none());
    let state = service
        .publication(std::slice::from_ref(&pending.id))
        .await
        .unwrap();
    assert!(state[&pending.id]
        .schedule
        .error
        .as_deref()
        .is_some_and(|error| error.contains("target filter")));
    assert!(matches!(
        service.discard_changes(&published.id).await,
        Err(ApplicationError::InvalidRelation(_))
    ));
    assert_eq!(
        service.preview(&published.id).await.unwrap().unwrap().data,
        json!({})
    );
}

#[tokio::test]
async fn scheduled_publish_and_expiry_keep_the_published_search_index_in_step() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let article = service
        .create_draft("articles", json!({"title": "Harbourlight"}))
        .await
        .unwrap();
    service
        .change_schedule(
            &article.id,
            ScheduleChange {
                version: 0,
                revision: article.revision,
                publish_at: Some(200),
                unpublish_at: None,
            },
            100,
        )
        .await
        .unwrap();
    let search = |scope| service.search("Harbourlight", Some("articles"), None, scope, false, 10);
    assert!(search(storage::SearchScope::Published)
        .await
        .unwrap()
        .is_empty());

    // A scheduled publish puts the record in the published index, as a manual publish does.
    service.apply_due_schedules(200).await.unwrap();
    assert_eq!(
        search(storage::SearchScope::Published).await.unwrap().len(),
        1
    );

    // A scheduled expiry takes it out again; the draft index keeps it.
    let version = service
        .repository()
        .publication(std::slice::from_ref(&article.id))
        .await
        .unwrap()
        .remove(&article.id)
        .unwrap()
        .schedule
        .version;
    service
        .change_schedule(
            &article.id,
            ScheduleChange {
                version,
                revision: article.revision,
                publish_at: None,
                unpublish_at: Some(300),
            },
            210,
        )
        .await
        .unwrap();
    service.apply_due_schedules(300).await.unwrap();
    assert!(search(storage::SearchScope::Published)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(search(storage::SearchScope::Draft).await.unwrap().len(), 1);
}

#[tokio::test]
async fn restoring_a_revision_keeps_the_fields_the_role_cannot_write() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
      featured: {type: text}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let first = service
        .create_draft("articles", json!({"title": "First", "featured": "gold"}))
        .await
        .unwrap();
    service
        .update_draft(&first.id, json!({"title": "Second", "featured": "silver"}))
        .await
        .unwrap();

    // A role that cannot write `featured` restores only the title.
    let mut restricted = TypePolicy::full_access();
    restricted
        .field_rules
        .insert("featured".into(), storage::FieldAccess::ReadOnly);
    service
        .restore_revision(&first.id, first.revision, &restricted)
        .await
        .unwrap();
    let draft = service.preview(&first.id).await.unwrap().unwrap();
    assert_eq!(draft.data, json!({"title": "First", "featured": "silver"}));

    // A role that can write everything restores the whole revision.
    service
        .restore_revision(&first.id, first.revision, &TypePolicy::full_access())
        .await
        .unwrap();
    let draft = service.preview(&first.id).await.unwrap().unwrap();
    assert_eq!(draft.data, json!({"title": "First", "featured": "gold"}));
}

#[tokio::test]
async fn copied_data_drops_the_fields_the_role_cannot_write() {
    let mut policy = TypePolicy::full_access();
    policy
        .field_rules
        .insert("featured".into(), storage::FieldAccess::Hidden);
    policy
        .field_rules
        .insert("slug".into(), storage::FieldAccess::ReadOnly);
    let copied = policy.without_unwritable_fields(&json!({
        "title": "Kept",
        "slug": "source-slug",
        "featured": "secret"
    }));
    assert_eq!(copied, json!({"title": "Kept"}));
    assert!(policy.is_field_writable("title"));
    assert!(!policy.is_field_writable("featured"));
    assert!(!policy.is_field_writable("slug"));
}

#[tokio::test]
async fn reference_labels_follow_the_read_rights_on_the_target_type() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  authors:
    name: Authors
    singular_name: Author
    label: name
    fields:
      name: {type: text, required: true}
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
      author: {type: relation, to: authors}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(
        registry,
        Arc::<storage::sqlite::SqliteRepository>::clone(&repository),
    );
    let author = service
        .create_draft("authors", json!({"name": "Secret Name"}))
        .await
        .unwrap();
    let article = service
        .create_draft("articles", json!({"title": "Story", "author": author.id}))
        .await
        .unwrap();
    // A custom role that can read articles but has no grant on authors.
    repository
        .upsert_role(storage::RoleDefinition {
            slug: "writer".into(),
            name: "Writer".into(),
            description: String::new(),
            is_system: false,
            is_admin: false,
            created_at: "1".into(),
            updated_at: "1".into(),
        })
        .await
        .unwrap();
    repository
        .upsert_role_permission(storage::RolePermission {
            role_slug: "writer".into(),
            record_type: "articles".into(),
            create_scope: storage::AccessScope::None,
            read_scope: storage::AccessScope::All,
            update_scope: storage::AccessScope::None,
            delete_scope: storage::AccessScope::None,
            publish_scope: storage::AccessScope::None,
            approve_scope: storage::AccessScope::None,
            request_review_scope: storage::AccessScope::None,
            field_rules: BTreeMap::new(),
        })
        .await
        .unwrap();
    let article_data = service.preview(&article.id).await.unwrap().unwrap().data;
    let writer = Role::Custom("writer".into());
    let hidden = service
        .readable_reference_labels("articles", &article_data, &writer, None)
        .await
        .unwrap();
    assert!(
        hidden.is_empty(),
        "label of an unreadable target leaked: {hidden:?}"
    );

    let visible = service
        .readable_reference_labels("articles", &article_data, &Role::Editor, None)
        .await
        .unwrap();
    assert_eq!(
        visible.get(&author.id).map(String::as_str),
        Some("Secret Name")
    );
}

#[tokio::test]
async fn translations_need_a_supported_locale_and_a_base_of_the_same_type() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
locales:
  default: en
  supported: [en, pl]
collections:
  authors:
    name: Authors
    singular_name: Author
    fields:
      name: {type: text, required: true}
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
    fields:
      title: {type: text, required: true, localized: true}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let base = service
        .create_draft("articles", json!({"title": "Hello"}))
        .await
        .unwrap();
    let author = service
        .create_draft("authors", json!({"name": "Ada"}))
        .await
        .unwrap();
    let refused = |result: Result<Record, ApplicationError>| {
        matches!(result, Err(ApplicationError::Validation(_)))
    };

    assert!(
        refused(
            service
                .create_draft_localized_by(
                    "articles",
                    json!({"title": "Hallo"}),
                    Some("de".into()),
                    Some(base.id.clone()),
                    None,
                )
                .await
        ),
        "unsupported locale was accepted"
    );
    assert!(
        refused(
            service
                .create_draft_localized_by(
                    "articles",
                    json!({"title": "Hallo"}),
                    Some("pl".into()),
                    Some(author.id.clone()),
                    None,
                )
                .await
        ),
        "base of another type was accepted"
    );
    assert!(
        refused(
            service
                .create_draft_localized_by(
                    "articles",
                    json!({"title": "Hallo"}),
                    Some("pl".into()),
                    Some("missing-base".into()),
                    None,
                )
                .await
        ),
        "unknown base was accepted"
    );
    let translation = service
        .create_draft_localized_by(
            "articles",
            json!({"title": "Cześć"}),
            Some("pl".into()),
            Some(base.id.clone()),
            None,
        )
        .await
        .unwrap();
    assert_eq!(translation.base_id.as_deref(), Some(base.id.as_str()));
}

#[tokio::test]
async fn stale_saved_revision_cannot_be_published() {
    let registry =
        Arc::new(Registry::from_yaml(include_str!("../../../contenttypes.yaml")).unwrap());
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let article = service
        .create_draft(
            "articles",
            json!({
                "title": "Article",
                "body": {"type": "doc", "content": [{"type": "paragraph", "content": [
                    {"type": "text", "text": "Łódź <tekst>", "marks": [{"type": "bold"}]}
                ]}]}
            }),
        )
        .await
        .unwrap();
    service.publish_snapshot(&article).await.unwrap();
    let first = service
        .update_draft(&article.id, json!({"title":"Editor A"}))
        .await
        .unwrap();
    let latest = service
        .update_draft(&article.id, json!({"title":"Editor B"}))
        .await
        .unwrap();
    assert!(matches!(
        service.publish_snapshot(&first).await,
        Err(ApplicationError::PublicationConflict)
    ));
    let public = service.public_record(&article.id).await.unwrap().unwrap();
    assert_eq!(public.revision, article.revision);
    let page = service
        .render_composition(
            include_str!("../../../themes/default/templates/record.html"),
            &public,
            RenderMode::Published,
        )
        .await
        .unwrap();
    assert!(page.contains("<p><strong>Łódź &lt;tekst&gt;</strong></p>"));
    service.publish_snapshot(&latest).await.unwrap();
    assert_eq!(
        service
            .public_record(&article.id)
            .await
            .unwrap()
            .unwrap()
            .data["title"],
        "Editor B"
    );
}

#[tokio::test]
async fn media_uploads_protect_file_facts_and_follow_reference_rules() {
    let registry = Arc::new(
            Registry::from_yaml(
                "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      title: {type: text}\n      image: {type: relation, to: media}\n",
            )
            .unwrap(),
        );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let root = std::env::temp_dir().join(format!("seder-media-service-{}", std::process::id()));
    let service =
        ContentService::new(registry, repository).with_media_store(MediaStore::new(&root, 64));
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x03\0\0\0\x02\x08\x06\0\0\0";

    for (name, bytes, message) in [
        ("empty.png", &b""[..], "Choose a file"),
        ("big.png", &[0_u8; 65][..], "larger than"),
        ("page.html", b"<html>", "not accepted"),
    ] {
        let Err(ApplicationError::Validation(errors)) = service.upload_media(name, bytes).await
        else {
            panic!("{name} was accepted");
        };
        assert_eq!(errors[0].path, "file");
        assert!(errors[0].message.contains(message), "{}", errors[0].message);
    }
    assert!(matches!(
        service
            .create_draft(MEDIA_TYPE, json!({"title": "x"}))
            .await,
        Err(ApplicationError::Validation(_))
    ));

    let media = service
        .upload_media("../Mapa Łodzi.png", png)
        .await
        .unwrap();
    assert_eq!(media.data["title"], "Mapa Łodzi");
    assert_eq!(media.data["filename"], "Mapa Łodzi.png");
    assert_eq!(media.data["mime"], "image/png");
    assert_eq!(media.data["width"], 3);
    let original = service
        .media_original(&media.id, true)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(original.bytes, png);

    let edited = service
            .update_draft(
                &media.id,
                json!({"title": "Map", "alt": "A map", "focal_x": 0.25, "mime": "text/html", "bytes": 1}),
            )
            .await
            .unwrap();
    assert_eq!(edited.data["mime"], "image/png");
    assert_eq!(edited.data["bytes"], png.len());
    assert_eq!(edited.data["alt"], "A map");

    let page = service
        .create_draft("pages", json!({"title": "Home", "image": media.id}))
        .await
        .unwrap();
    assert!(matches!(
        service.delete_draft(&media.id).await,
        Err(ApplicationError::RecordReferenced(_))
    ));
    service
        .update_draft(&page.id, json!({"title": "Home"}))
        .await
        .unwrap();

    service.unpublish(&media.id).await.unwrap();
    assert!(service
        .media_original(&media.id, true)
        .await
        .unwrap()
        .is_none());
    assert!(service
        .media_original(&media.id, false)
        .await
        .unwrap()
        .is_some());
    assert!(service.delete_draft(&media.id).await.unwrap());
    assert!(
        root.join("originals")
            .join(format!("{}.png", media.id))
            .exists(),
        "trashing keeps the original until the record is purged"
    );
    assert!(service.purge_record(&media.id).await.unwrap());
    assert!(!root
        .join("originals")
        .join(format!("{}.png", media.id))
        .exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn media_variants_crop_at_the_focal_point_and_follow_publication() {
    use image::{GenericImageView, ImageFormat, Rgba, RgbaImage};
    let registry =
        Arc::new(Registry::from_yaml(include_str!("../../../contenttypes.yaml")).unwrap());
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let root = std::env::temp_dir().join(format!("seder-variants-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let store = MediaStore::new(&root, 1024 * 1024)
        .with_derivatives(media::DEFAULT_PRESETS)
        .unwrap();
    assert_eq!(store.preset_names(), ["card", "large", "lqip", "thumb"]);
    let service = ContentService::new(registry, repository).with_media_store(store);

    // Red on the left half, blue on the right.
    let picture = RgbaImage::from_fn(400, 200, |x, _| {
        if x < 200 {
            Rgba([220, 20, 20, 255])
        } else {
            Rgba([20, 20, 220, 255])
        }
    });
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(picture)
        .write_to(&mut std::io::Cursor::new(&mut png), ImageFormat::Png)
        .unwrap();
    let media = service.upload_media("split.png", &png).await.unwrap();
    let headers = axum::http::HeaderMap::new();
    let centre = |focal_x: f64| {
        let service = &service;
        let id = media.id.clone();
        let headers = headers.clone();
        async move {
            service
                .update_draft(
                    &id,
                    json!({"title": "Split", "focal_x": focal_x, "focal_y": 0.5}),
                )
                .await
                .unwrap();
            service.publish(&id).await.unwrap();
            let response = service
                .media_variant(&id, "thumb", "png", true, &headers)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(response.status(), 200);
            assert_eq!(response.headers()["content-type"], "image/png");
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let variant = image::load_from_memory(&body).unwrap();
            assert_eq!(variant.dimensions(), (320, 320));
            variant.get_pixel(160, 160)
        }
    };
    assert!(
        centre(0.05).await[0] > 150,
        "a left focal point keeps the red half"
    );
    assert!(
        centre(0.95).await[2] > 150,
        "a right focal point keeps the blue half"
    );

    // Built-in LQIP preset renders a tiny 32px blurred placeholder (ADR 0080).
    let lqip_resp = service
        .media_variant(&media.id, "lqip", "png", true, &headers)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lqip_resp.status(), 200);
    let lqip_bytes = axum::body::to_bytes(lqip_resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let lqip_img = image::load_from_memory(&lqip_bytes).unwrap();
    assert_eq!(lqip_img.width(), 32);

    // Non-destructive CropBox isolates the blue right half even when focal_x is left.
    service
        .update_draft(
            &media.id,
            json!({
                "title": "Split",
                "focal_x": 0.05,
                "focal_y": 0.5,
                "crop_x": 0.5,
                "crop_y": 0.0,
                "crop_w": 0.5,
                "crop_h": 1.0
            }),
        )
        .await
        .unwrap();
    service.publish(&media.id).await.unwrap();
    let cropped_resp = service
        .media_variant(&media.id, "thumb", "png", true, &headers)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cropped_resp.status(), 200);
    let cropped_bytes = axum::body::to_bytes(cropped_resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let cropped_img = image::load_from_memory(&cropped_bytes).unwrap();
    let px = cropped_img.get_pixel(160, 160);
    assert!(
        px[2] > 150 && px[0] < 80,
        "crop box isolates the right blue half: got {px:?}"
    );

    for (preset, extension) in [("missing", "png"), ("thumb", "gif"), ("thumb", "")] {
        assert!(service
            .media_variant(&media.id, preset, extension, true, &headers)
            .await
            .unwrap()
            .is_none());
    }
    let svg = service
        .upload_media("logo.svg", b"<svg xmlns='http://www.w3.org/2000/svg'/>")
        .await
        .unwrap();
    assert!(service
        .media_variant(&svg.id, "thumb", "webp", true, &headers)
        .await
        .unwrap()
        .is_none());

    let assets = service
        .referenced_media(
            "articles",
            &json!({"cover_image": media.id}),
            RenderMode::Published,
        )
        .await
        .unwrap();
    assert_eq!(
        assets[&media.id]["variants"]["card"],
        format!("/media/{}/card.webp", media.id)
    );

    let article = service
        .create_draft(
            "articles",
            json!({"title": "Split", "cover_image": media.id, "body": {"type": "doc", "content": [
                {"type": "image", "attrs": {"media": media.id, "alt": "Split"}}
            ]}}),
        )
        .await
        .unwrap();
    service.publish(&article.id).await.unwrap();
    let public = service.public_record(&article.id).await.unwrap().unwrap();
    let html = service
        .render_composition(
            include_str!("../../../themes/default/templates/record.html"),
            &public,
            RenderMode::Published,
        )
        .await
        .unwrap();
    assert!(
        html.contains(&format!("/media/{}/large.webp\" alt=\"Split\"", media.id)),
        "{html}"
    );
    assert!(html.contains(&format!("&#x2f;media&#x2f;{}&#x2f;large.webp", media.id)));
    service.delete_draft(&article.id).await.unwrap();

    service.unpublish(&media.id).await.unwrap();
    assert!(service
        .media_variant(&media.id, "thumb", "webp", true, &headers)
        .await
        .unwrap()
        .is_none());
    assert!(service
        .media_variant(&media.id, "thumb", "webp", false, &headers)
        .await
        .unwrap()
        .is_some());

    let cached_files = || {
        fn count(path: &std::path::Path) -> usize {
            std::fs::read_dir(path).map_or(0, |entries| {
                entries
                    .flatten()
                    .map(|entry| {
                        let path = entry.path();
                        if path.is_dir() {
                            count(&path)
                        } else {
                            1
                        }
                    })
                    .sum()
            })
        }
        count(&root.join("cache"))
    };
    assert!(cached_files() > 0);
    service.delete_draft(&media.id).await.unwrap();
    service.delete_draft(&svg.id).await.unwrap();
    service.purge_record(&media.id).await.unwrap();
    service.purge_record(&svg.id).await.unwrap();
    assert_eq!(cached_files(), 0, "deleting media purges its variants");
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn rich_text_images_reference_media_and_render_per_use_text() {
    let registry =
        Arc::new(Registry::from_yaml(include_str!("../../../contenttypes.yaml")).unwrap());
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let root = std::env::temp_dir().join(format!("seder-rich-images-{}", std::process::id()));
    let service =
        ContentService::new(registry, repository).with_media_store(MediaStore::new(&root, 1024));
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x03\0\0\0\x02\x08\x06\0\0\0";
    let image = service.upload_media("pier.png", png).await.unwrap();
    let pdf = service
        .upload_media("notes.pdf", b"%PDF-1.7\n")
        .await
        .unwrap();
    let body = |media: &str| {
        json!({"type": "doc", "content": [
            {"type": "paragraph", "content": [{"type": "text", "text": "Before"}]},
            {"type": "image", "attrs": {"media": media, "alt": "Pier <north>", "caption": "Gdańsk & Sopot"}}
        ]})
    };
    let Err(ApplicationError::Validation(errors)) = service
        .create_draft("articles", json!({"title": "x", "body": body(&pdf.id)}))
        .await
    else {
        panic!("a PDF was accepted as a rich text image");
    };
    assert_eq!(errors[0].path, "body.content[1].attrs.media");
    assert!(matches!(
        service
            .create_draft("articles", json!({"title": "x", "body": body("missing")}))
            .await,
        Err(ApplicationError::InvalidRelation(_))
    ));

    let article = service
        .create_draft(
            "articles",
            json!({"title": "Harbour", "body": body(&image.id)}),
        )
        .await
        .unwrap();
    assert_eq!(
        article.data["body"]["content"][1]["attrs"]["media"],
        image.id
    );
    service.publish(&article.id).await.unwrap();
    assert!(matches!(
        service.delete_draft(&image.id).await,
        Err(ApplicationError::RecordReferenced(_))
    ));
    let public = service.public_record(&article.id).await.unwrap().unwrap();
    let template = include_str!("../../../themes/default/templates/record.html");
    let html = service
        .render_composition(template, &public, RenderMode::Published)
        .await
        .unwrap();
    assert!(html.contains(&format!(
            "<figure><img src=\"/media/{}/original.png\" alt=\"Pier &lt;north&gt;\" width=\"3\" height=\"2\" loading=\"lazy\"><figcaption>Gdańsk &amp; Sopot</figcaption></figure>",
            image.id
        )), "{html}");

    service.unpublish(&image.id).await.unwrap();
    let html = service
        .render_composition(template, &public, RenderMode::Published)
        .await
        .unwrap();
    assert!(
        !html.contains("<figure><img"),
        "unpublished media stay out of public pages"
    );
    let preview = service
        .render_composition(template, &public, RenderMode::Draft)
        .await
        .unwrap();
    assert!(preview.contains(&format!("/admin/media/{}/original", image.id)));
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn table_fields_reference_cell_images_and_render_in_the_default_theme() {
    let registry = Arc::new(
            Registry::from_yaml(
                "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      title: {type: text}\n      prices: {type: table, cells: [text, image]}\n",
            )
            .unwrap(),
        );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let root = std::env::temp_dir().join(format!("seder-table-field-{}", std::process::id()));
    let service =
        ContentService::new(registry, repository).with_media_store(MediaStore::new(&root, 1024));
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x03\0\0\0\x02\x08\x06\0\0\0";
    let image = service.upload_media("ferry.png", png).await.unwrap();
    let pdf = service
        .upload_media("fares.pdf", b"%PDF-1.7\n")
        .await
        .unwrap();
    let prices = |media: &str| {
        json!({"type": "table", "content": [{"type": "tableRow", "content": [
            {"type": "tableHeader", "content": [{"type": "paragraph", "content": [{"type": "text", "text": "Ferry <fast>"}]}]},
            {"type": "tableHeader", "content": [{"type": "image", "attrs": {"media": media, "alt": "Ferry"}}]}
        ]}]})
    };
    let Err(ApplicationError::Validation(errors)) = service
        .create_draft("pages", json!({"title": "x", "prices": prices(&pdf.id)}))
        .await
    else {
        panic!("a PDF was accepted as a table image");
    };
    assert_eq!(
        errors[0].path,
        "prices.content[0].content[1].content[0].attrs.media"
    );

    let page = service
        .create_draft(
            "pages",
            json!({"title": "Fares", "prices": prices(&image.id)}),
        )
        .await
        .unwrap();
    service.publish(&page.id).await.unwrap();
    assert!(matches!(
        service.delete_draft(&image.id).await,
        Err(ApplicationError::RecordReferenced(_))
    ));
    let public = service.public_record(&page.id).await.unwrap().unwrap();
    let template = include_str!("../../../themes/default/templates/record.html");
    let html = service
        .render_composition(template, &public, RenderMode::Published)
        .await
        .unwrap();
    assert!(html.contains(&format!(
            "<table><tbody><tr><th scope=\"col\"><p>Ferry &lt;fast&gt;</p></th><th scope=\"col\"><figure><img src=\"/media/{}/original.png\" alt=\"Ferry\" width=\"3\" height=\"2\" loading=\"lazy\"></figure></th></tr></tbody></table>",
            image.id
        )), "{html}");
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn asset_fields_check_kinds_limits_and_resolve_published_media() {
    let registry = Arc::new(
            Registry::from_yaml(
                "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      title: {type: text}\n      cover_image: {type: image}\n      download: {type: file}\n      gallery: {type: image, multiple: true, limit: 2}\n",
            )
            .unwrap(),
        );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let root = std::env::temp_dir().join(format!("seder-asset-fields-{}", std::process::id()));
    let service =
        ContentService::new(registry, repository).with_media_store(MediaStore::new(&root, 1024));
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x03\0\0\0\x02\x08\x06\0\0\0";
    let first = service.upload_media("first.png", png).await.unwrap();
    let second = service.upload_media("second.png", png).await.unwrap();
    let pdf = service
        .upload_media("report.pdf", b"%PDF-1.7\n")
        .await
        .unwrap();
    service
        .update_draft(
            &first.id,
            json!({"title": "First", "alt": "A \"quoted\" <harbour>"}),
        )
        .await
        .unwrap();
    service.publish(&first.id).await.unwrap();

    let Err(ApplicationError::Validation(errors)) = service
        .create_draft(
            "pages",
            json!({"title": "x", "cover_image": pdf.id, "gallery": [first.id, pdf.id]}),
        )
        .await
    else {
        panic!("a PDF was accepted in an image field");
    };
    let paths: Vec<_> = errors.iter().map(|error| error.path.as_str()).collect();
    assert_eq!(paths, ["cover_image", "gallery[1]"]);
    assert!(matches!(
        service
            .create_draft(
                "pages",
                json!({"title": "x", "gallery": [first.id, second.id, first.id]})
            )
            .await,
        Err(ApplicationError::Validation(_))
    ));
    assert!(matches!(
        service
            .create_draft("pages", json!({"title": "x", "download": "missing"}))
            .await,
        Err(ApplicationError::InvalidRelation(_))
    ));

    let page = service
            .create_draft(
                "pages",
                json!({"title": "Harbour", "cover_image": first.id, "download": pdf.id, "gallery": [second.id, first.id]}),
            )
            .await
            .unwrap();
    service.publish(&page.id).await.unwrap();
    let public = service.public_record(&page.id).await.unwrap().unwrap();
    assert_eq!(public.data["gallery"], json!([second.id, first.id]));

    service.unpublish(&second.id).await.unwrap();
    let assets = service
        .referenced_media("pages", &public.data, RenderMode::Published)
        .await
        .unwrap();
    assert_eq!(assets.len(), 2, "unpublished media are left out");
    assert_eq!(
        assets[&first.id]["url"],
        format!("/media/{}/original.png", first.id)
    );
    assert_eq!(assets[&pdf.id]["mime"], "application/pdf");
    let drafts = service
        .referenced_media("pages", &public.data, RenderMode::Draft)
        .await
        .unwrap();
    assert_eq!(
        drafts[&second.id]["url"],
        format!("/admin/media/{}/original", second.id)
    );

    let html = service
        .render_composition(
            include_str!("../../../themes/default/templates/record.html"),
            &public,
            RenderMode::Published,
        )
        .await
        .unwrap();
    assert!(html.contains(&format!(
            // MiniJinja escapes `/` in attributes; browsers decode it.
            "<img src=\"&#x2f;media&#x2f;{}&#x2f;original.png\" alt=\"A &quot;quoted&quot; &lt;harbour&gt;\" width=\"3\" height=\"2\"",
            first.id
        )));
    assert_eq!(
        html.matches("<img").count(),
        2,
        "cover and the published gallery image"
    );
    assert!(matches!(
        service.delete_draft(&first.id).await,
        Err(ApplicationError::RecordReferenced(_))
    ));
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn schedules_validate_times_and_record_failed_publications() {
    let registry =
        Arc::new(Registry::from_yaml(include_str!("../../../contenttypes.yaml")).unwrap());
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let target = service
        .create_draft("articles", json!({"title": "Target"}))
        .await
        .unwrap();
    let host = service
        .create_draft(
            "articles",
            json!({"title": "Host", "related_article": target.id}),
        )
        .await
        .unwrap();
    async fn current(service: &ContentService, id: &str) -> Publication {
        let mut states = service.publication(&[id.to_string()]).await.unwrap();
        states.remove(id).unwrap()
    }
    let state = current(&service, &host.id).await;
    let change = |publish_at, unpublish_at, state: &Publication| ScheduleChange {
        version: state.schedule.version,
        revision: state.draft_revision,
        publish_at,
        unpublish_at,
    };
    for (publish_at, unpublish_at) in [(Some(10), None), (Some(200), Some(150)), (None, Some(200))]
    {
        assert!(matches!(
            service
                .change_schedule(&host.id, change(publish_at, unpublish_at, &state), 100)
                .await,
            Err(ApplicationError::InvalidSchedule(_))
        ));
    }
    service
        .change_schedule(&host.id, change(Some(200), None, &state), 100)
        .await
        .unwrap();
    assert!(matches!(
        service
            .change_schedule(&host.id, change(Some(300), None, &state), 100)
            .await,
        Err(ApplicationError::ScheduleConflict)
    ));

    // The draft drops the reference, so the target can be deleted, but the
    // pinned revision still points at it.
    service
        .update_draft(&host.id, json!({"title": "Host"}))
        .await
        .unwrap();
    assert!(service.delete_draft(&target.id).await.unwrap());
    service.apply_due_schedules(200).await.unwrap();
    assert!(service.public_record(&host.id).await.unwrap().is_none());
    let failed = current(&service, &host.id).await;
    assert!(failed
        .schedule
        .error
        .as_deref()
        .is_some_and(|error| error.contains("related_article")));
    service.apply_due_schedules(300).await.unwrap();
    assert!(service.public_record(&host.id).await.unwrap().is_none());
}

#[tokio::test]
async fn two_hosts_resolve_the_same_component_at_publication_without_losing_order() {
    let registry =
        Arc::new(Registry::from_yaml(include_str!("../../../contenttypes.yaml")).unwrap());
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(
        registry,
        Arc::<storage::sqlite::SqliteRepository>::clone(&repository),
    );
    let template = include_str!("../../../themes/default/templates/record.html");
    let component = service.create_draft("calls_to_action", json!({
            "title": "Registration", "label": "Join & learn", "destination": "https://example.com/signup"
        })).await.unwrap();
    let inline = json!({"type":"text", "data":{"content":"Local text"}});
    let reference = json!({"type":"cta", "ref":component.id});
    let first = service
        .create_draft(
            "articles",
            json!({"title":"First","body_blocks":[inline,reference]}),
        )
        .await
        .unwrap();
    let second = service
        .create_draft(
            "articles",
            json!({"title":"Second","body_blocks":[reference,inline]}),
        )
        .await
        .unwrap();
    assert!(service.publish(&first.id).await.unwrap());
    assert!(service.publish(&second.id).await.unwrap());
    let first_public = service.public_record(&first.id).await.unwrap().unwrap();
    let second_public = service.public_record(&second.id).await.unwrap().unwrap();
    let render = |record, mode| service.render_composition(template, record, mode);
    assert!(!render(&first_public, RenderMode::Published)
        .await
        .unwrap()
        .contains("Join"));
    assert!(render(&first, RenderMode::Draft)
        .await
        .unwrap()
        .contains("Join &amp; learn"));

    assert!(service.publish(&component.id).await.unwrap());
    let first_html = render(&first_public, RenderMode::Published).await.unwrap();
    let second_html = render(&second_public, RenderMode::Published).await.unwrap();
    let link = "<a href=\"https:&#x2f;&#x2f;example.com&#x2f;signup\">Join &amp; learn</a>";
    assert!(
        first_html.contains(link) && second_html.contains(link),
        "{first_html}\n{second_html}"
    );
    assert!(first_html.find("Local text") < first_html.find(link));
    assert!(second_html.find(link) < second_html.find("Local text"));

    service.update_draft(&component.id, json!({
            "title": "Registration", "label": "Register today", "destination": "https://example.com/register"
        })).await.unwrap();
    assert!(render(&first_public, RenderMode::Published)
        .await
        .unwrap()
        .contains(link));
    assert!(render(&second, RenderMode::Draft)
        .await
        .unwrap()
        .contains("Register today"));
    assert!(service.publish(&component.id).await.unwrap());
    for host in [&first_public, &second_public] {
        assert!(render(host, RenderMode::Published)
            .await
            .unwrap()
            .contains("Register today"));
    }

    let stale = repository
        .create(&CreateRecord {
            record_type: "articles".to_string(),
            data: json!({"title":"Stale","body_blocks":[{"type":"cta","ref":"missing"}]}),
            locale: Some("pl".to_string()),
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    assert!(render(&stale, RenderMode::Draft)
        .await
        .unwrap()
        .contains("body_blocks[0].ref: component &#x27;missing&#x27; is unavailable for pl"));
    assert!(!render(&stale, RenderMode::Published)
        .await
        .unwrap()
        .contains("unavailable"));
}

#[test]
fn collection_relation_values_keep_indexed_paths() {
    let registry = Registry::from_yaml(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      sections:\n        type: collection\n        fields:\n          author:\n            type: relation\n            to: authors\n  authors:\n    name: Authors\n    singular_name: Author\n    fields:\n      name:\n        type: text\n",
        )
        .unwrap();
    let field = &registry.collections["articles"].fields["sections"];
    let mut references = Vec::new();

    collect_relation_references(
        "sections",
        field,
        &json!([{"author": "author-1"}, {"author": "author-2"}]),
        &mut references,
    );

    assert_eq!(
        references,
        vec![
            RelationReference {
                path: "sections[0].author".to_string(),
                target_type: "authors".to_string(),
                target_id: "author-1".to_string(),
                filter: Map::new(),
            },
            RelationReference {
                path: "sections[1].author".to_string(),
                target_type: "authors".to_string(),
                target_id: "author-2".to_string(),
                filter: Map::new(),
            },
        ]
    );
}

#[tokio::test]
async fn draft_preview_and_published_rendering_share_the_same_content_rules() {
    let registry = Arc::new(
            Registry::from_yaml(
                "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title:\n        type: text\n        required: true\n      published:\n        type: boolean\n        default: false\n      summary:\n        type: textarea\n        default: Draft summary\n      status:\n        type: select\n        options:\n          draft: Draft\n          live: Live\n        default: draft\n      sections:\n        type: collection\n        fields:\n          heading:\n            type: text\n",
            )
            .unwrap(),
        );
    let repository = storage::create_repository(":memory:").await.unwrap();
    let service = ContentService::new(registry, Arc::from(repository));
    let draft = service
        .create_draft("articles", json!({"title": "<script>alert(1)</script>"}))
        .await
        .unwrap();

    assert!(service.public_record(&draft.id).await.unwrap().is_none());
    assert_eq!(draft.data["published"], false);
    assert_eq!(draft.data["summary"], "Draft summary");
    assert_eq!(draft.data["status"], "draft");
    assert_eq!(draft.data["sections"], json!([]));
    let preview = service.preview(&draft.id).await.unwrap().unwrap();
    let html = render_record("<h1>{{ record.data.title }}</h1>", &preview).unwrap();
    assert!(html.contains("&lt;script&gt;"));

    service.publish(&draft.id).await.unwrap();
    assert_eq!(
        service
            .public_record(&draft.id)
            .await
            .unwrap()
            .unwrap()
            .data,
        draft.data
    );
}

#[tokio::test]
async fn publishing_scalar_values_are_prepared_across_the_lifecycle() {
    let registry = Arc::new(
            Registry::from_yaml(
                "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title:\n        type: text\n        required: true\n      slug:\n        type: slug\n        required: true\n        uses: title\n        max_length: 100\n      publication_date:\n        type: date\n        default: '2026-12-13'\n      published_at:\n        type: datetime\n        default: '2026-12-13T12:15:30+02:00'\n      rating:\n        type: number\n        min: 0\n        max: 5\n        default: 1.5\n      metadata:\n        type: set\n        fields:\n          slug:\n            type: slug\n          published_at:\n            type: datetime\n",
            )
            .unwrap(),
        );
    let repository = storage::create_repository(":memory:").await.unwrap();
    let service = ContentService::new(registry, Arc::from(repository));
    let draft = service
        .create_draft(
            "articles",
            json!({
                "title": "Zażółć gęślą jaźń",
                "published_at": "2026-12-13T14:30:00+02:00",
                "rating": 4.5,
                "metadata": {
                    "slug": "Déjà vu",
                    "published_at": "2026-12-13T12:15:30+02:00"
                }
            }),
        )
        .await
        .unwrap();

    assert_eq!(draft.data["slug"], "zazolc-gesla-jazn");
    assert_eq!(draft.data["publication_date"], "2026-12-13");
    assert_eq!(draft.data["published_at"], "2026-12-13T12:30:00Z");
    assert_eq!(draft.data["rating"], 4.5);
    assert_eq!(draft.data["metadata"]["slug"], "deja-vu");
    assert_eq!(
        draft.data["metadata"]["published_at"],
        "2026-12-13T10:15:30Z"
    );

    let updated = service
        .update_draft(&draft.id, json!({"title": "A completely different title"}))
        .await
        .unwrap();
    assert_eq!(updated.data["slug"], "zazolc-gesla-jazn");
    assert_eq!(updated.data["published_at"], "2026-12-13T10:15:30Z");

    let regenerated = service
        .update_draft(
            &draft.id,
            json!({"title": "A completely different title", "slug": ""}),
        )
        .await
        .unwrap();
    assert_eq!(regenerated.data["slug"], "a-completely-different-title");

    let overridden = service
        .update_draft(
            &draft.id,
            json!({"title": "Ignored for slug", "slug": "Własny Slug"}),
        )
        .await
        .unwrap();
    assert_eq!(overridden.data["slug"], "wlasny-slug");
}

#[tokio::test]
async fn trashed_records_leave_active_reads_and_restore_or_purge_cleanly() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
      slug: {type: slug}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let first = service
        .create_draft("articles", json!({"title": "One", "slug": "hello"}))
        .await
        .unwrap();

    assert!(service
        .delete_draft_by(&first.id, Some("user-1"))
        .await
        .unwrap());
    assert!(service.preview(&first.id).await.unwrap().is_none());
    let trashed = service.read_trashed(&first.id).await.unwrap().unwrap();
    assert_eq!(trashed.deleted_by.as_deref(), Some("user-1"));
    assert_eq!(service.list_trash(None, 10, 0).await.unwrap().len(), 1);

    // A trashed record does not hold its slug.
    let replacement = service
        .create_draft("articles", json!({"title": "Two", "slug": "hello"}))
        .await
        .unwrap();
    // Restoring now collides with the live slug and must fail without overwriting.
    assert!(matches!(
        service.restore_record(&first.id).await,
        Err(ApplicationError::Validation(_))
    ));
    assert!(service.read_trashed(&first.id).await.unwrap().is_some());

    assert!(service.delete_draft(&replacement.id).await.unwrap());
    let restored = service.restore_record(&first.id).await.unwrap().unwrap();
    assert_eq!(restored.data["slug"], "hello");
    assert!(service.read_trashed(&first.id).await.unwrap().is_none());
    assert!(service.preview(&first.id).await.unwrap().is_some());

    // Retention: nothing is old enough at t=0; everything is at a far-future clock.
    assert!(service.delete_draft(&first.id).await.unwrap());
    assert_eq!(service.purge_expired_trash(0, 1).await.unwrap(), 0);
    assert_eq!(service.purge_expired_trash(i64::MAX, 1).await.unwrap(), 2);
    assert!(service.list_trash(None, 10, 0).await.unwrap().is_empty());
}

async fn review_service(extra: &str) -> ContentService {
    let registry = Arc::new(
        Registry::from_yaml(&format!(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {{type: text}}
{extra}
"#
        ))
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    ContentService::new(registry, repository)
}

#[tokio::test]
async fn approval_workflow_blocks_publication_until_another_reviewer_approves() {
    let service = review_service("    workflow: approval").await;
    let draft = service
        .create_draft("articles", json!({"title": "Hello"}))
        .await
        .unwrap();

    let blocked = service.publish_snapshot(&draft).await;
    assert!(matches!(blocked, Err(ApplicationError::ReviewRequired)));

    service.request_review(&draft.id, "author").await.unwrap();
    let self_approval = service
        .decide_review(&draft.id, ReviewDecision::Approve, "author", None)
        .await;
    assert!(matches!(
        self_approval,
        Err(ApplicationError::InvalidReview(_))
    ));

    service
        .decide_review(&draft.id, ReviewDecision::Approve, "editor", None)
        .await
        .unwrap();
    let current = service.preview(&draft.id).await.unwrap().unwrap();
    service.publish_snapshot(&current).await.unwrap();
}

#[tokio::test]
async fn editing_after_approval_invalidates_the_decision() {
    let service = review_service("    workflow: approval").await;
    let draft = service
        .create_draft("articles", json!({"title": "Hello"}))
        .await
        .unwrap();
    service.request_review(&draft.id, "author").await.unwrap();
    service
        .decide_review(&draft.id, ReviewDecision::Approve, "editor", None)
        .await
        .unwrap();

    service
        .update_draft(&draft.id, json!({"title": "Changed after approval"}))
        .await
        .unwrap();
    let edited = service.preview(&draft.id).await.unwrap().unwrap();
    assert!(matches!(
        service.publish_snapshot(&edited).await,
        Err(ApplicationError::ReviewRequired)
    ));
}

#[tokio::test]
async fn publish_on_approve_publishes_the_approved_revision() {
    let service = review_service("    workflow: approval\n    publish_on_approve: true").await;
    let draft = service
        .create_draft("articles", json!({"title": "Hello"}))
        .await
        .unwrap();
    service.request_review(&draft.id, "author").await.unwrap();
    service
        .decide_review(&draft.id, ReviewDecision::Approve, "editor", None)
        .await
        .unwrap();

    let publication = service
        .publication(std::slice::from_ref(&draft.id))
        .await
        .unwrap();
    assert_eq!(publication[&draft.id].status, PublicationStatus::Published);
}

#[tokio::test]
async fn types_without_workflow_publish_without_review() {
    let service = review_service("").await;
    let draft = service
        .create_draft("articles", json!({"title": "Hello"}))
        .await
        .unwrap();
    service.publish_snapshot(&draft).await.unwrap();
}

#[tokio::test]
async fn accept_lists_limit_which_media_a_field_may_reference() {
    let registry = Arc::new(
        Registry::from_yaml(
            "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      title: {type: text}\n      handout: {type: file, accept: [pdf, docx]}\n      cover: {type: image, accept: [png]}\n      plain_file: {type: file}\n",
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let root = std::env::temp_dir().join(format!("seder-accept-{}", std::process::id()));
    let service =
        ContentService::new(registry, repository).with_media_store(MediaStore::new(&root, 4096));
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x03\0\0\0\x02\x08\x06\0\0\0";
    // A real JPEG: a bare JFIF stub has no frame header, so its size cannot be read.
    let mut jpeg = Vec::new();
    image::DynamicImage::ImageRgb8(image::RgbImage::new(3, 2))
        .write_to(
            &mut std::io::Cursor::new(&mut jpeg),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
    let pdf = service
        .upload_media("brief.pdf", b"%PDF-1.7\n")
        .await
        .unwrap();
    let csv = service
        .upload_media("table.csv", b"a,b\n1,2\n")
        .await
        .unwrap();
    let text = service
        .upload_media("note.txt", b"plain words")
        .await
        .unwrap();
    let photo = service.upload_media("photo.png", png).await.unwrap();
    let other_photo = service.upload_media("other.jpg", &jpeg).await.unwrap();
    for id in [&pdf.id, &csv.id, &text.id, &photo.id, &other_photo.id] {
        service.publish(id).await.unwrap();
    }

    // A file field with accept takes only the listed formats.
    assert!(service
        .create_draft("pages", json!({"title": "ok", "handout": pdf.id}))
        .await
        .is_ok());
    let Err(ApplicationError::Validation(errors)) = service
        .create_draft("pages", json!({"title": "x", "handout": csv.id}))
        .await
    else {
        panic!("csv accepted by a pdf/docx field");
    };
    assert_eq!(errors[0].path, "handout");
    assert_eq!(errors[0].message, "expected a file of type: pdf, docx");

    // An image field with accept is narrower than images in general.
    assert!(service
        .create_draft("pages", json!({"title": "ok", "cover": photo.id}))
        .await
        .is_ok());
    let Err(ApplicationError::Validation(errors)) = service
        .create_draft("pages", json!({"title": "x", "cover": other_photo.id}))
        .await
    else {
        panic!("jpg accepted by a png-only image field");
    };
    assert_eq!(errors[0].path, "cover");

    // A file field without accept keeps taking any format, as before.
    assert!(service
        .create_draft("pages", json!({"title": "ok", "plain_file": text.id}))
        .await
        .is_ok());
}

#[tokio::test]
async fn uploads_file_into_logical_folders_and_pickers_filter_by_them() {
    let registry = Arc::new(
        Registry::from_yaml(
            "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      title: {type: text}\n      cover: {type: image, folder: pages/covers}\n",
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let root = std::env::temp_dir().join(format!("seder-folders-{}", std::process::id()));
    let service =
        ContentService::new(registry, repository).with_media_store(MediaStore::new(&root, 4096));
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x03\0\0\0\x02\x08\x06\0\0\0";
    let cover = service
        .upload_media_in(Some("pages/covers"), "cover.png", png)
        .await
        .unwrap();
    let loose = service.upload_media("loose.png", png).await.unwrap();
    assert_eq!(cover.data["folder"], "pages/covers");
    assert!(loose.data.get("folder").is_none());

    assert!(matches!(
        service
            .upload_media_in(Some("../escape"), "x.png", png)
            .await,
        Err(ApplicationError::Validation(_))
    ));

    let mut filter = serde_json::Map::new();
    filter.insert("folder".into(), json!("pages/covers"));
    let options = service
        .filtered_record_options("media", "", 50, &filter)
        .await
        .unwrap();
    let ids: Vec<_> = options.iter().map(|option| option.id.as_str()).collect();
    assert_eq!(ids, [cover.id.as_str()]);
}

#[tokio::test]
async fn unreachable_scanner_refuses_the_upload_and_stores_nothing() {
    let registry = Arc::new(
        Registry::from_yaml("collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      title: {type: text}\n")
            .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let root = std::env::temp_dir().join(format!("seder-scan-{}", std::process::id()));
    let store = MediaStore::new(&root, 4096)
        .with_scanner(media::Scanner::parse(&format!("clamd://127.0.0.1:{port}")).unwrap());
    let service = ContentService::new(registry, repository).with_media_store(store);
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x03\0\0\0\x02\x08\x06\0\0\0";
    let Err(ApplicationError::Validation(errors)) = service.upload_media("a.png", png).await else {
        panic!("upload accepted without a scanner");
    };
    assert!(errors[0].message.contains("unavailable"));
    assert!(service
        .filtered_record_options("media", "", 10, &serde_json::Map::new())
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn a_decision_is_refused_when_the_review_already_moved_on() {
    let registry = Arc::new(
        Registry::from_yaml(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    workflow: approval\n    fields:\n      title: {type: text}\n",
        )
        .unwrap(),
    );
    let repository: Arc<dyn storage::Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, Arc::clone(&repository) as Arc<dyn Repository>);
    let draft = service
        .create_draft("articles", json!({"title": "Hello"}))
        .await
        .unwrap();
    service.request_review(&draft.id, "author").await.unwrap();

    // A second reviewer read the request while it was still waiting.
    let waiting = repository.review_state(&draft.id).await.unwrap().unwrap();
    assert_eq!(waiting.status, storage::ReviewStatus::InReview);

    service
        .decide_review(&draft.id, ReviewDecision::Approve, "editor", None)
        .await
        .unwrap();

    // Its late rejection must not overwrite the approval.
    let mut late = waiting.clone();
    late.status = storage::ReviewStatus::Rejected;
    late.decided_by = Some("second-editor".to_string());
    assert!(!repository
        .decide_review_state(&late, Vec::new())
        .await
        .unwrap());

    let stored = repository.review_state(&draft.id).await.unwrap().unwrap();
    assert_eq!(stored.status, storage::ReviewStatus::Approved);
    assert_eq!(stored.decided_by.as_deref(), Some("editor"));
}

#[tokio::test]
async fn queued_webhook_is_signed_and_marked_delivered_once_the_receiver_answers() {
    // Their receivers listen on loopback; deliveries to private targets need this opt-in.
    std::env::set_var("WEBHOOK_ALLOW_PRIVATE_HOSTS", "1");
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let seen_clone = std::sync::Arc::clone(&seen);
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            // Read until the headers and the full Content-Length body have arrived: the client
            // may send them in separate writes, and one read can return the headers alone.
            let mut data = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                data.extend_from_slice(&chunk[..n]);
                if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&data[..end]).to_ascii_lowercase();
                    let len = head
                        .lines()
                        .find_map(|l| {
                            l.strip_prefix("content-length:")?
                                .trim()
                                .parse::<usize>()
                                .ok()
                        })
                        .unwrap_or(0);
                    if data.len() >= end + 4 + len {
                        break;
                    }
                }
            }
            *seen_clone.lock().unwrap() = String::from_utf8_lossy(&data).to_string();
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    let yaml = format!(
        "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {{type: text}}\nwebhooks:\n  - name: rebuild\n    url: http://127.0.0.1:{port}/hook\n    events: [record.published]\n    secret: test-secret\n"
    );
    let registry = Arc::new(Registry::from_yaml(&yaml).unwrap());
    let repository: Arc<dyn storage::Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, Arc::clone(&repository) as Arc<dyn Repository>);
    let draft = service
        .create_draft("articles", json!({"title": "Hello"}))
        .await
        .unwrap();
    service.publish_snapshot(&draft).await.unwrap();

    let queued = repository.recent_webhook_deliveries(10).await.unwrap();
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].status, "pending");
    assert!(queued[0].signature.is_some(), "signature stored at enqueue");
    assert!(
        queued[0].signature_v2.is_some(),
        "timestamped signature stored at enqueue"
    );
    assert!(
        queued[0].signed_at.is_some(),
        "signing time stored at enqueue"
    );

    let attempted = crate::webhooks::process_due(repository.as_ref(), 10)
        .await
        .unwrap();
    assert_eq!(attempted, 1);
    let done = repository.recent_webhook_deliveries(1).await.unwrap();
    assert_eq!(done[0].status, "delivered");
    assert_eq!(done[0].attempts, 1);
    let request = seen.lock().unwrap().clone();
    // HTTP header names are case-insensitive; the client may send them lowercased.
    let lower = request.to_ascii_lowercase();
    assert!(lower.contains("x-seder-signature:"), "request: {request}");
    // The V2 signature covers the signing time and the body, and the time is sent too.
    let header = |name: &str| -> Option<String> {
        lower.lines().find_map(|line| {
            line.strip_prefix(&format!("{name}:"))
                .map(|v| v.trim().to_string())
        })
    };
    let timestamp = header("x-seder-timestamp").expect("timestamp header");
    let v2 = header("x-seder-signature-v2").expect("v2 signature header");
    let body = request.split("\r\n\r\n").nth(1).unwrap_or_default();
    assert_eq!(
        Some(timestamp.clone()),
        queued[0].signed_at.map(|t| t.to_string())
    );
    assert_eq!(
        v2,
        crate::webhooks::sign_payload("test-secret", format!("{timestamp}.{body}").as_bytes())
    );
    assert_ne!(
        v2,
        crate::webhooks::sign_payload("test-secret", body.as_bytes()),
        "the V2 signature must bind the time, not only the body"
    );
    assert!(
        lower.contains("x-seder-event: record.published"),
        "request: {request}"
    );
}

/// One hidden value, read through every public service path that returns or matches record
/// data. Each assertion names the surface it guards.
#[tokio::test]
async fn hidden_value_stays_out_of_every_public_service_path() {
    const SECRET: &str = "matrix-secret-value";
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, searchable: true}
      slug: {type: slug, uses: title}
      internal_notes: {type: text, searchable: true}
    permissions:
      hidden_from_public: [internal_notes]
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let article = service
        .create_draft(
            "articles",
            json!({"title": "Visible title", "slug": "visible-title", "internal_notes": SECRET}),
        )
        .await
        .unwrap();
    assert!(service.publish(&article.id).await.unwrap());

    // Record by id, as REST and GraphQL read it.
    let by_id = service.public_record(&article.id).await.unwrap().unwrap();
    let by_id = service.public_record_view(by_id);
    assert!(
        !by_id.data.to_string().contains(SECRET),
        "by id: {}",
        by_id.data
    );

    // Record by slug.
    let by_slug = service
        .public_record_by_slug("articles", "visible-title", None)
        .await
        .unwrap()
        .unwrap();
    assert!(!by_slug.record.data.to_string().contains(SECRET), "by slug");

    // Listing.
    let listed = service.all_published("articles").await.unwrap();
    for resolved in listed {
        let record = service.public_record_view(resolved.record);
        assert!(!record.data.to_string().contains(SECRET), "list");
    }

    // Filter, predicate and reference-free query: a hit on the hidden value must be empty.
    let by_filter = serde_json::Map::from_iter([("internal_notes".to_string(), json!(SECRET))]);
    let filtered = service
        .query_published(
            "articles",
            crate::query::PublishedQuery {
                legacy_filter: Some(&Value::Object(by_filter)),
                predicates: &[],
                locale: None,
                references_id: None,
                sort: None,
                limit: 10,
                offset: 0,
            },
        )
        .await
        .unwrap();
    assert!(filtered.is_empty(), "filter oracle");

    // Published search, including the index built at startup.
    service.reindex_search().await.unwrap();
    let hits = service
        .search(
            SECRET,
            Some("articles"),
            None,
            storage::SearchScope::Published,
            false,
            10,
        )
        .await
        .unwrap();
    assert!(hits.is_empty(), "published search");
}

#[tokio::test]
async fn published_composition_strips_hidden_fields_without_the_caller() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    permissions:
      hidden_from_public: [internal_notes]
    fields:
      title: {type: text}
      internal_notes: {type: text}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    // The caller passes the unstripped record, as a regression in a handler would.
    let record = service
        .create_draft(
            "articles",
            json!({"title": "Visible", "internal_notes": "render-secret"}),
        )
        .await
        .unwrap();
    let template = "{{ record.data.title }}|{{ record.data.internal_notes }}";
    let published = service
        .render_composition(template, &record, RenderMode::Published)
        .await
        .unwrap();
    assert!(published.contains("Visible"), "{published}");
    assert!(!published.contains("render-secret"), "{published}");
    let draft = service
        .render_composition(template, &record, RenderMode::Draft)
        .await
        .unwrap();
    assert!(
        draft.contains("render-secret"),
        "editors preview keeps hidden fields: {draft}"
    );
}

#[tokio::test]
async fn webhook_payloads_leave_out_fields_hidden_from_the_public() {
    let yaml = "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    permissions:\n      hidden_from_public: [internal_notes]\n    fields:\n      title: {type: text}\n      internal_notes: {type: text}\nwebhooks:\n  - name: rebuild\n    url: http://127.0.0.1:9/hook\n    events: [record.published]\n";
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repository: Arc<dyn storage::Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, Arc::clone(&repository) as Arc<dyn Repository>);
    let draft = service
        .create_draft(
            "articles",
            json!({"title": "Hello", "internal_notes": "webhook-secret"}),
        )
        .await
        .unwrap();
    service.publish_snapshot(&draft).await.unwrap();
    let queued = repository.recent_webhook_deliveries(10).await.unwrap();
    assert_eq!(queued.len(), 1);
    assert!(
        !queued[0].body.contains("webhook-secret"),
        "{}",
        queued[0].body
    );
    assert!(queued[0].body.contains("Hello"), "{}", queued[0].body);
}

#[tokio::test]
async fn an_unreachable_receiver_is_retried_with_backoff_and_survives_restart() {
    // Their receivers listen on loopback; deliveries to private targets need this opt-in.
    std::env::set_var("WEBHOOK_ALLOW_PRIVATE_HOSTS", "1");
    // Bind and drop to obtain a port that nothing listens on.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let yaml = format!(
        "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {{type: text}}\nwebhooks:\n  - name: rebuild\n    url: http://127.0.0.1:{port}/hook\n    events: [record.published]\n"
    );
    let registry = Arc::new(Registry::from_yaml(&yaml).unwrap());
    let repository: Arc<dyn storage::Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, Arc::clone(&repository) as Arc<dyn Repository>);
    let draft = service
        .create_draft("articles", json!({"title": "Hello"}))
        .await
        .unwrap();
    service.publish_snapshot(&draft).await.unwrap();

    crate::webhooks::process_due(repository.as_ref(), 10)
        .await
        .unwrap();
    let after = repository
        .recent_webhook_deliveries(1)
        .await
        .unwrap()
        .remove(0);
    assert_eq!(after.status, "pending");
    assert_eq!(after.attempts, 1);
    assert!(after
        .last_error
        .as_deref()
        .unwrap_or_default()
        .contains("transport"));
    assert!(after.next_attempt_at > crate::webhooks::unix_now());

    // Not due yet, so a second pass attempts nothing.
    assert_eq!(
        crate::webhooks::process_due(repository.as_ref(), 10)
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn failed_role_lookup_denies_instead_of_falling_back_to_defaults() {
    let dir = std::env::temp_dir().join(format!(
        "seder-policy-fail-closed-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("seder.db");
    let repository = storage::sqlite::SqliteRepository::connect(path.to_str().unwrap())
        .await
        .unwrap();
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TABLE role_permissions")
        .unwrap();
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
"#,
        )
        .unwrap(),
    );
    let service = ContentService::new(registry, Arc::new(repository));

    let policy = service
        .resolve_policy("articles", &storage::Role::Editor)
        .await;
    assert_eq!(policy, TypePolicy::deny_all());
}

#[tokio::test]
async fn trashed_records_cannot_be_edited_or_published_and_singletons_stay_unique_on_restore() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
singletons:
  settings:
    name: Settings
    singular_name: Settings
    fields:
      name: {type: text}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);

    let article = service
        .create_draft("articles", json!({"title": "Gone"}))
        .await
        .unwrap();
    assert!(service.delete_draft(&article.id).await.unwrap());
    assert!(service
        .update_draft(&article.id, json!({"title": "Edited"}))
        .await
        .is_err());
    assert!(!service.publish(&article.id).await.unwrap());
    assert!(service.read_trashed(&article.id).await.unwrap().is_some());

    let first = service
        .create_draft("settings", json!({"name": "A"}))
        .await
        .unwrap();
    assert!(service.delete_draft(&first.id).await.unwrap());
    service
        .create_draft("settings", json!({"name": "B"}))
        .await
        .unwrap();
    assert!(service.restore_record(&first.id).await.is_err());
    assert!(service.read_trashed(&first.id).await.unwrap().is_some());
}

#[tokio::test]
async fn publish_pinned_to_a_revision_refuses_text_saved_after_the_read() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
      slug: {type: slug}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let draft = service
        .create_draft("articles", json!({"title": "One", "slug": "pinned"}))
        .await
        .unwrap();
    let read_revision = draft.revision;
    // Someone saves a newer draft after the client read revision N.
    let newer = service
        .update_draft_checked(&draft.id, json!({"title": "Two", "slug": "pinned"}), None)
        .await
        .unwrap();
    assert!(matches!(
        service.publish_expected(&draft.id, read_revision).await,
        Err(ApplicationError::PublicationConflict)
    ));
    assert!(service.public_record(&draft.id).await.unwrap().is_none());
    // Publishing the revision the client actually saved succeeds.
    assert!(service
        .publish_expected(&draft.id, newer.revision)
        .await
        .unwrap());
    assert!(service.public_record(&draft.id).await.unwrap().is_some());
}

#[tokio::test]
async fn withdrawal_webhooks_carry_the_published_revision_not_the_draft() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
webhooks:
  - name: hook
    url: "https://hooks.example.test/hook"
    events: [record.unpublished, record.deleted]
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(
        registry,
        Arc::<storage::sqlite::SqliteRepository>::clone(&repository),
    );
    let article = service
        .create_draft("articles", json!({"title": "Published title"}))
        .await
        .unwrap();
    service.publish(&article.id).await.unwrap();
    // The draft moves on; the withdrawal event must still describe what was live.
    service
        .update_draft(&article.id, json!({"title": "Unpublished draft title"}))
        .await
        .unwrap();

    assert!(service.unpublish(&article.id).await.unwrap());
    let due = repository
        .due_webhook_deliveries(crate::webhooks::unix_now() + 3_600, 10)
        .await
        .unwrap();
    let unpublished: Vec<_> = due
        .iter()
        .filter(|delivery| delivery.event == "record.unpublished")
        .collect();
    assert_eq!(unpublished.len(), 1);
    assert!(
        unpublished[0].body.contains("Published title"),
        "{}",
        unpublished[0].body
    );
    assert!(!unpublished[0].body.contains("Unpublished draft title"));
}

#[tokio::test]
async fn translation_publication_queues_one_event_per_change_with_the_locale() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: default
    fields:
      title: {type: text, localized: true}
webhooks:
  - name: hook
    url: "https://hooks.example.test/hook"
    events: [translation.published, translation.unpublished]
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(
        registry,
        Arc::<storage::sqlite::SqliteRepository>::clone(&repository),
    );
    let article = service
        .create_draft("articles", json!({"title": "Hello"}))
        .await
        .unwrap();
    service.publish(&article.id).await.unwrap();
    service
        .save_translation(&article.id, "pl", json!({"title": "Cześć"}))
        .await
        .unwrap();
    let queued = |event: &'static str| {
        let repository = Arc::clone(&repository);
        async move {
            repository
                .recent_webhook_deliveries(50)
                .await
                .unwrap()
                .into_iter()
                .filter(|delivery| delivery.event == event)
                .collect::<Vec<_>>()
        }
    };

    assert!(service
        .publish_translation(&article.id, "pl")
        .await
        .unwrap());
    let published = queued("translation.published").await;
    assert_eq!(published.len(), 1, "one delivery per publish");
    assert!(
        published[0].body.contains("Cześć") && published[0].body.contains("\"locale\":\"pl\""),
        "{}",
        published[0].body
    );

    // Withdrawing carries the live text, even after the draft moves on.
    service
        .save_translation(&article.id, "pl", json!({"title": "Nowy szkic"}))
        .await
        .unwrap();
    assert!(service
        .unpublish_translation(&article.id, "pl")
        .await
        .unwrap());
    let withdrawn = queued("translation.unpublished").await;
    assert_eq!(withdrawn.len(), 1);
    assert!(withdrawn[0].body.contains("Cześć"), "{}", withdrawn[0].body);
    assert!(!withdrawn[0].body.contains("Nowy szkic"));
    // Per-record FIFO ordering holds `translation.unpublished` behind pending `translation.published`.
    let due_now = repository
        .due_webhook_deliveries(crate::webhooks::unix_now() + 3_600, 50)
        .await
        .unwrap();
    assert!(due_now.iter().any(|d| d.event == "translation.published"));
    assert!(!due_now.iter().any(|d| d.event == "translation.unpublished"));

    // Withdrawing nothing queues nothing.
    assert!(!service
        .unpublish_translation(&article.id, "pl")
        .await
        .unwrap());
    assert_eq!(queued("translation.unpublished").await.len(), 1);
}

#[tokio::test]
async fn form_webhook_is_queued_durably_with_its_submission() {
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let submission = crate::FormSubmission {
        id: "sub-1".into(),
        form_key: "contact".into(),
        data: json!({"email": "a@example.org"}),
        status: "unread".into(),
        submitted_at: "1".into(),
        ip_hash: None,
    };
    let outbox = vec![crate::webhooks::form_webhook_delivery(
        "https://hooks.example.org/form",
        "contact",
        &submission,
    )];
    repository
        .create_form_submission(&submission, outbox)
        .await
        .unwrap();
    let due = repository
        .due_webhook_deliveries(crate::webhooks::unix_now(), 10)
        .await
        .unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].event, "form.submitted");
    assert!(due[0].body.contains("sub-1"), "{}", due[0].body);
}

#[tokio::test]
async fn queued_form_email_round_trips_and_completes_without_smtp() {
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let form: schema::FormDefinition = serde_json::from_value(json!({
        "name": "Contact",
        "fields": {"email": {"type": "text"}}
    }))
    .unwrap();
    let submission = crate::FormSubmission {
        id: "sub-9".into(),
        form_key: "contact".into(),
        data: json!({"email": "a@example.org"}),
        status: "unread".into(),
        submitted_at: "1".into(),
        ip_hash: Some("hash".into()),
    };
    let outbox = vec![crate::webhooks::form_email_delivery(
        "contact",
        &form,
        &submission,
    )];
    repository
        .create_form_submission(&submission, outbox)
        .await
        .unwrap();
    let due = repository
        .due_webhook_deliveries(crate::webhooks::unix_now(), 10)
        .await
        .unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].event, crate::webhooks::FORM_EMAIL_EVENT);
    assert!(due[0].body.contains("sub-9") && due[0].body.contains("Contact"));
    // Without SMTP the worker completes the row rather than leaving it pending.
    crate::webhooks::process_due(repository.as_ref(), 10)
        .await
        .unwrap();
    let after = repository.recent_webhook_deliveries(5).await.unwrap();
    assert_eq!(after[0].status, "delivered", "{after:?}");
}

#[tokio::test]
async fn every_publication_reaches_the_change_notifier() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let registry = Arc::new(
        Registry::from_yaml(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text}\n",
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let seen = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&seen);
    service.set_change_notifier(move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    let record = service
        .create_draft("articles", json!({"title": "Hello"}))
        .await
        .unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), 0);
    service.publish(&record.id).await.unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), 1);
    service.unpublish(&record.id).await.unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn scheduled_publication_reaches_the_change_notifier() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let registry = Arc::new(
        Registry::from_yaml(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text}\n",
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let seen = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&seen);
    service.set_change_notifier(move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    let draft = service
        .create_draft("articles", json!({"title": "Later"}))
        .await
        .unwrap();
    let mut states = service
        .publication(std::slice::from_ref(&draft.id))
        .await
        .unwrap();
    let state = states.remove(&draft.id).unwrap();
    service
        .change_schedule(
            &draft.id,
            ScheduleChange {
                version: state.schedule.version,
                revision: state.draft_revision,
                publish_at: Some(100),
                unpublish_at: None,
            },
            50,
        )
        .await
        .unwrap();
    assert_eq!(seen.load(Ordering::SeqCst), 0);
    service.apply_due_schedules(150).await.unwrap();
    assert_eq!(
        seen.load(Ordering::SeqCst),
        1,
        "scheduled publish must reach the mirror"
    );
}

#[tokio::test]
async fn published_translation_index_never_holds_unpublished_shared_fields() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: default
    fields:
      title: {type: text, localized: true, searchable: true}
      shared_code: {type: text, searchable: true}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let article = service
        .create_draft(
            "articles",
            json!({"title": "Hello", "shared_code": "shared-one"}),
        )
        .await
        .unwrap();
    service.publish(&article.id).await.unwrap();
    // The shared field is edited but not published; a translation is published after it.
    service
        .update_draft(
            &article.id,
            json!({"shared_code": "unpublished-shared-text"}),
        )
        .await
        .unwrap();
    service
        .save_translation(&article.id, "pl", json!({"title": "Cześć"}))
        .await
        .unwrap();
    service
        .publish_translation(&article.id, "pl")
        .await
        .unwrap();

    let published = service
        .search(
            "unpublished",
            Some("articles"),
            Some("pl"),
            storage::SearchScope::Published,
            false,
            10,
        )
        .await
        .unwrap();
    assert!(
        published.is_empty(),
        "published index holds unpublished shared text"
    );
    let drafts = service
        .search(
            "unpublished",
            Some("articles"),
            Some("pl"),
            storage::SearchScope::Draft,
            false,
            10,
        )
        .await
        .unwrap();
    assert_eq!(drafts.len(), 1, "drafts still find the edit");
}

#[tokio::test]
async fn translation_search_rows_follow_base_publish_unpublish_and_restore() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: default
    fields:
      title: {type: text, localized: true, searchable: true}
      shared_code: {type: text, searchable: true}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let article = service
        .create_draft(
            "articles",
            json!({"title": "Hello", "shared_code": "old-code"}),
        )
        .await
        .unwrap();
    service.publish(&article.id).await.unwrap();
    service
        .save_translation(&article.id, "pl", json!({"title": "Cześć"}))
        .await
        .unwrap();
    service
        .publish_translation(&article.id, "pl")
        .await
        .unwrap();
    let find = |query: &'static str, scope| {
        let service = &service;
        async move {
            service
                .search(query, Some("articles"), Some("pl"), scope, false, 10)
                .await
                .unwrap()
                .len()
        }
    };

    // A Fields-mode translation merges the base, so a base publish reaches its published row.
    service
        .update_draft(&article.id, json!({"shared_code": "fresh-code"}))
        .await
        .unwrap();
    assert_eq!(find("fresh", storage::SearchScope::Published).await, 0);
    service.publish(&article.id).await.unwrap();
    assert_eq!(find("fresh", storage::SearchScope::Published).await, 1);
    assert_eq!(find("fresh", storage::SearchScope::Draft).await, 1);

    // Unpublishing the base takes its translation rows out of the published index too.
    assert!(service.unpublish(&article.id).await.unwrap());
    assert_eq!(find("Cześć", storage::SearchScope::Published).await, 0);
    assert_eq!(find("fresh", storage::SearchScope::Published).await, 0);

    // Trash removes every row; restoring brings back the draft translation rows.
    service.delete_draft(&article.id).await.unwrap();
    assert_eq!(find("Cześć", storage::SearchScope::Draft).await, 0);
    service.restore_record(&article.id).await.unwrap();
    assert_eq!(find("Cześć", storage::SearchScope::Draft).await, 1);
}

#[tokio::test]
async fn public_queries_cannot_filter_or_sort_on_hidden_from_public_fields() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
      priority: {type: integer}
      internal_notes: {type: text}
    permissions:
      hidden_from_public: [internal_notes, priority]
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let article = service
        .create_draft(
            "articles",
            json!({"title": "One", "priority": 7, "internal_notes": "secret-note"}),
        )
        .await
        .unwrap();
    assert!(service.publish(&article.id).await.unwrap());

    let by_hidden_value =
        serde_json::Map::from_iter([("internal_notes".to_string(), json!("secret-note"))]);
    let found = service
        .query_published(
            "articles",
            crate::query::PublishedQuery {
                legacy_filter: Some(&Value::Object(by_hidden_value)),
                predicates: &[],
                locale: None,
                references_id: None,
                sort: None,
                limit: 10,
                offset: 0,
            },
        )
        .await
        .unwrap();
    assert!(found.is_empty(), "filter on a hidden value must not match");

    let visible = service
        .query_published(
            "articles",
            crate::query::PublishedQuery {
                legacy_filter: None,
                predicates: &[],
                locale: None,
                references_id: None,
                sort: None,
                limit: 10,
                offset: 0,
            },
        )
        .await
        .unwrap();
    assert_eq!(visible.len(), 1);
    assert!(visible[0].record.data.get("internal_notes").is_none());
    assert!(visible[0].record.data.get("priority").is_none());
}

/// The public predicate and sort paths must not separate records by a hidden value: a
/// predicate on the hidden value matches nothing, and sorting by it gives the same order
/// as not sorting at all.
#[tokio::test]
async fn public_predicates_and_sorts_cannot_order_by_hidden_values() {
    use crate::query::{Direction, Operator, Predicate, Sort};
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
      priority: {type: integer}
    permissions:
      hidden_from_public: [priority]
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    for (title, priority) in [("First", 9), ("Second", 1), ("Third", 5)] {
        let article = service
            .create_draft("articles", json!({"title": title, "priority": priority}))
            .await
            .unwrap();
        assert!(service.publish(&article.id).await.unwrap());
    }

    async fn published_ids(
        service: &ContentService,
        predicates: &[Predicate],
        sort: Option<Sort<'_>>,
    ) -> Vec<String> {
        service
            .query_published(
                "articles",
                crate::query::PublishedQuery {
                    legacy_filter: None,
                    predicates,
                    locale: None,
                    references_id: None,
                    sort,
                    limit: 10,
                    offset: 0,
                },
            )
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.record.id)
            .collect()
    }

    let by_value = [Predicate {
        field: "priority".into(),
        operator: Operator::Equal,
        value: json!(9),
    }];
    assert!(
        published_ids(&service, &by_value, None).await.is_empty(),
        "a predicate on a hidden value must match nothing"
    );

    let unsorted = published_ids(&service, &[], None).await;
    assert_eq!(unsorted.len(), 3);
    for direction in [Direction::Ascending, Direction::Descending] {
        let sorted = published_ids(
            &service,
            &[],
            Some(Sort {
                field: "priority",
                direction,
            }),
        )
        .await;
        assert_eq!(
            sorted, unsorted,
            "sorting on a hidden value must not reorder the public list"
        );
    }
}

#[tokio::test]
async fn hidden_translation_values_do_not_leak_through_derived_fields() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: default
      public_fallback: default
    permissions:
      hidden_from_public: [internal_notes]
    fields:
      title: {type: text, required: true, localized: true}
      slug: {type: slug, uses: title, localized: true}
      internal_notes: {type: text, localized: true}
      teaser: {type: text, localized: true, fallback: internal_notes}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let record = service
        .create_draft(
            "articles",
            json!({"title": "Hello", "slug": "hello", "internal_notes": "en-secret"}),
        )
        .await
        .unwrap();
    service.publish(&record.id).await.unwrap();
    service
        .save_translation(
            &record.id,
            "pl",
            json!({"title": "Cześć", "slug": "czesc", "internal_notes": "pl-secret"}),
        )
        .await
        .unwrap();
    service.publish_translation(&record.id, "pl").await.unwrap();

    let view = service
        .public_record_view_localized(&record.id, Some("pl"))
        .await
        .unwrap()
        .unwrap();
    let text = serde_json::to_string(&view.record.data).unwrap();
    assert!(!text.contains("pl-secret"), "{text}");
    assert!(!text.contains("en-secret"), "{text}");
    assert!(!text.contains("internal_notes"), "{text}");
}

#[tokio::test]
async fn hidden_slug_field_removes_locale_alternates_from_public_views() {
    let yaml = |hidden: &str| {
        format!(
            r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: default
      public_fallback: default
    permissions:
      hidden_from_public: [{hidden}]
    fields:
      title: {{type: text, required: true, localized: true}}
      slug: {{type: slug, uses: title, localized: true}}
"#
        )
    };
    for (hidden, expect_alternates) in [("", true), ("slug", false)] {
        let registry = Arc::new(Registry::from_yaml(&yaml(hidden)).unwrap());
        let repository = Arc::new(
            storage::sqlite::SqliteRepository::connect(":memory:")
                .await
                .unwrap(),
        );
        let service = ContentService::new(registry, repository);
        let record = service
            .create_draft("articles", json!({"title": "Hello", "slug": "hello"}))
            .await
            .unwrap();
        service.publish(&record.id).await.unwrap();
        service
            .save_translation(&record.id, "pl", json!({"title": "Cześć", "slug": "czesc"}))
            .await
            .unwrap();
        service.publish_translation(&record.id, "pl").await.unwrap();

        let view = service
            .public_record_view_localized(&record.id, Some("pl"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            !view.alternates.is_empty(),
            expect_alternates,
            "hidden={hidden:?}"
        );
    }
}

#[tokio::test]
async fn published_translation_index_never_contains_unpublished_shared_text() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: default
      public_fallback: default
    fields:
      title: {type: text, required: true, localized: true}
      note: {type: text, searchable: true}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let record = service
        .create_draft(
            "articles",
            json!({"title": "Hello", "note": "published-note"}),
        )
        .await
        .unwrap();
    service.publish(&record.id).await.unwrap();
    // The shared field changes in the draft only; it is not published.
    service
        .update_draft(
            &record.id,
            json!({"title": "Hello", "note": "unpublished-secret"}),
        )
        .await
        .unwrap();
    service
        .save_translation(&record.id, "pl", json!({"title": "Cześć"}))
        .await
        .unwrap();
    service.publish_translation(&record.id, "pl").await.unwrap();

    let leaked = service
        .search(
            "unpublished",
            Some("articles"),
            Some("pl"),
            SearchScope::Published,
            false,
            10,
        )
        .await
        .unwrap();
    assert!(leaked.is_empty(), "{leaked:?}");
}

#[tokio::test]
async fn translation_publication_follows_the_approval_workflow() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    workflow: approval
    localisation:
      mode: fields
      fallback: default
      public_fallback: default
    fields:
      title: {type: text, required: true, localized: true}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let record = service
        .create_draft("articles", json!({"title": "Hello"}))
        .await
        .unwrap();

    service
        .save_translation(&record.id, "pl", json!({"title": "Cześć"}))
        .await
        .unwrap();
    assert!(matches!(
        service.publish_translation(&record.id, "pl").await,
        Err(ApplicationError::ReviewRequired)
    ));

    service.request_review(&record.id, "author").await.unwrap();
    service
        .decide_review(&record.id, ReviewDecision::Approve, "editor", None)
        .await
        .unwrap();
    assert!(service.publish_translation(&record.id, "pl").await.unwrap());

    // Editing the translation after approval makes the approval stale again.
    service
        .save_translation(
            &record.id,
            "pl",
            json!({"title": "Zmienione po zatwierdzeniu"}),
        )
        .await
        .unwrap();
    assert!(matches!(
        service.publish_translation(&record.id, "pl").await,
        Err(ApplicationError::ReviewRequired)
    ));
}

#[tokio::test]
async fn localised_slug_lookup_finds_a_translated_slug_and_refuses_other_locales() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: default
      public_fallback: default
    fields:
      title: {type: text, required: true, localized: true}
      slug: {type: slug, uses: title, localized: true}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let record = service
        .create_draft("articles", json!({"title": "Hello", "slug": "hello"}))
        .await
        .unwrap();
    service.publish(&record.id).await.unwrap();
    service
        .save_translation(
            &record.id,
            "pl",
            json!({"title": "Cześć", "slug": "czesc-dalej"}),
        )
        .await
        .unwrap();
    service.publish_translation(&record.id, "pl").await.unwrap();

    let found = service
        .public_record_by_slug("articles", "czesc-dalej", Some("pl"))
        .await
        .unwrap()
        .expect("translated slug resolves in its locale");
    assert_eq!(found.record.id, record.id);
    // The English slug is not a Polish slug, so the Polish lookup must not match it.
    assert!(service
        .public_record_by_slug("articles", "hello", Some("pl"))
        .await
        .unwrap()
        .is_none());
    assert!(service
        .public_record_by_slug("articles", "nieistniejacy", Some("pl"))
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn slug_backfill_claims_existing_records_and_reports_duplicates() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  pages:
    name: Pages
    singular_name: Page
    fields:
      title: {type: text, required: true}
      slug: {type: slug, uses: title}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    // Written straight to storage, as records from before claims existed were.
    for title in ["Same", "Same", "Unique"] {
        repository
            .create(&storage::CreateRecord {
                record_type: "pages".into(),
                data: json!({"title": title, "slug": title.to_lowercase()}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
    }
    let service = ContentService::new(
        registry,
        Arc::<storage::sqlite::SqliteRepository>::clone(&repository),
    );
    let problems = service.backfill_slug_claims().await.unwrap();
    assert_eq!(problems.len(), 1, "{problems:?}");
    // The claimed record now holds its slug: a new draft with it is refused.
    let error = service
        .create_draft("pages", json!({"title": "Unique", "slug": "unique"}))
        .await
        .expect_err("claimed slug is taken");
    assert!(
        matches!(error, ApplicationError::Validation(_)),
        "{error:?}"
    );
}

#[tokio::test]
async fn slug_backfill_claims_translations_in_locale() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
locales:
  default: en
  supported: [en, pl]
collections:
  pages:
    name: Pages
    singular_name: Page
    localisation:
      mode: fields
      fallback: default
      public_fallback: default
    fields:
      title: {type: text, required: true, localized: true}
      slug: {type: slug, uses: title, localized: true}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let mut ids = Vec::new();
    for slug in ["base-a", "base-b"] {
        let record = repository
            .create(&storage::CreateRecord {
                record_type: "pages".into(),
                data: json!({"title": slug, "slug": slug}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
        ids.push(record.id);
    }
    // Two translations with the same Polish slug, written without claims.
    for id in &ids {
        repository
            .upsert_translation(id, "pl", &json!({"slug": "czesc"}), Vec::new(), None)
            .await
            .unwrap();
    }
    let service = ContentService::new(
        registry,
        Arc::<storage::sqlite::SqliteRepository>::clone(&repository),
    );
    let problems = service.backfill_slug_claims().await.unwrap();
    assert_eq!(problems.len(), 1, "{problems:?}");
    // The first record in id order holds the Polish slug, so a third record cannot take it.
    let third = repository
        .create(&storage::CreateRecord {
            record_type: "pages".into(),
            data: json!({"title": "c", "slug": "base-c"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let refused = repository
        .upsert_translation(
            &third.id,
            "pl",
            &json!({"slug": "czesc"}),
            Vec::new(),
            Some(vec![storage::SlugClaim {
                scope: storage::ClaimScope::Translation,
                field: "slug".into(),
                locale: "pl".into(),
                value: "czesc".into(),
                source: storage::ClaimSource::Draft,
            }]),
        )
        .await;
    assert!(
        refused.is_err(),
        "backfilled translation claim blocks a new holder"
    );
}

#[tokio::test]
async fn scheduled_publish_is_refused_when_its_approval_no_longer_stands() {
    let service = review_service("    workflow: approval").await;
    let draft = service
        .create_draft("articles", json!({"title": "Approved"}))
        .await
        .unwrap();
    service.request_review(&draft.id, "author").await.unwrap();
    service
        .decide_review(&draft.id, ReviewDecision::Approve, "editor", None)
        .await
        .unwrap();
    let mut states = service
        .publication(std::slice::from_ref(&draft.id))
        .await
        .unwrap();
    let state = states.remove(&draft.id).unwrap();
    service
        .change_schedule(
            &draft.id,
            ScheduleChange {
                version: state.schedule.version,
                revision: state.draft_revision,
                publish_at: Some(100),
                unpublish_at: None,
            },
            50,
        )
        .await
        .unwrap();

    // A newer draft goes to review. The scheduled revision's approval no longer applies,
    // so the publish that comes due must not put it live.
    service
        .update_draft(&draft.id, json!({"title": "Newer"}))
        .await
        .unwrap();
    service.request_review(&draft.id, "author").await.unwrap();
    service.apply_due_schedules(150).await.unwrap();
    assert!(service.public_record(&draft.id).await.unwrap().is_none());
}

/// Scheduled publication of revision A when a newer unpublished draft B exists must send
/// revision A (never draft B) to both the webhook outbox and the published search index.
#[tokio::test]
async fn scheduled_publish_of_revision_a_never_leaks_newer_draft_b_to_webhook_or_published_search()
{
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: { type: text, required: true, searchable: true }
      body: { type: textarea, searchable: true }
webhooks:
  - name: notify
    url: https://example.invalid/hook
    events: [record.published]
    types: [articles]
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repo: Arc<dyn Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, Arc::clone(&repo));

    let rev_a = service
        .create_draft(
            "articles",
            json!({ "title": "Public Alpha", "body": "publictokenclean" }),
        )
        .await
        .unwrap();
    let state = service
        .publication(std::slice::from_ref(&rev_a.id))
        .await
        .unwrap()
        .remove(&rev_a.id)
        .unwrap();
    service
        .change_schedule(
            &rev_a.id,
            ScheduleChange {
                version: state.schedule.version,
                revision: rev_a.revision,
                publish_at: Some(100),
                unpublish_at: None,
            },
            50,
        )
        .await
        .unwrap();

    // Save a newer unpublished draft B before the scheduled publish fires.
    service
        .update_draft(
            &rev_a.id,
            json!({ "title": "Secret Draft Beta", "body": "secretdraftleak" }),
        )
        .await
        .unwrap();

    service.apply_due_schedules(150).await.unwrap();

    // 1. Live record must be revision A.
    let published = service
        .public_record(&rev_a.id)
        .await
        .unwrap()
        .expect("revision A must be published");
    assert_eq!(published.revision, rev_a.revision);
    assert_eq!(published.data["title"], "Public Alpha");

    // 2. Webhook outbox payload must carry revision A, never draft B.
    let deliveries = repo.recent_webhook_deliveries(10).await.unwrap();
    assert_eq!(deliveries.len(), 1);
    assert!(
        deliveries[0].body.contains("Public Alpha")
            && deliveries[0].body.contains("publictokenclean"),
        "webhook must carry scheduled revision A: {}",
        deliveries[0].body
    );
    assert!(
        !deliveries[0].body.contains("Secret Draft Beta")
            && !deliveries[0].body.contains("secretdraftleak"),
        "webhook leaked unpublished draft B: {}",
        deliveries[0].body
    );

    // 3. Published search index must contain revision A and NEVER draft B.
    let pub_hits_a = service
        .search(
            "publictokenclean",
            Some("articles"),
            None,
            SearchScope::Published,
            false,
            10,
        )
        .await
        .unwrap();
    assert_eq!(pub_hits_a.len(), 1);
    let pub_hits_b = service
        .search(
            "secretdraftleak",
            Some("articles"),
            None,
            SearchScope::Published,
            false,
            10,
        )
        .await
        .unwrap();
    assert!(
        pub_hits_b.is_empty(),
        "published search index leaked unpublished draft B: {pub_hits_b:?}"
    );

    // 4. Draft search index still sees draft B, and verify_store passes cleanly.
    let draft_hits_b = service
        .search(
            "secretdraftleak",
            Some("articles"),
            None,
            SearchScope::Draft,
            false,
            10,
        )
        .await
        .unwrap();
    assert_eq!(draft_hits_b.len(), 1);
    let report = service.verify_store().await.unwrap();
    assert!(
        report.is_ok(),
        "store must verify clean after scheduled publish with newer draft: {:?}",
        report.issues
    );
}

#[tokio::test]
async fn audit_event_ids_are_unique_within_one_second() {
    let registry =
        Arc::new(Registry::from_yaml(include_str!("../../../contenttypes.yaml")).unwrap());
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    for _ in 0..50 {
        service
            .record_audit(None, "tester", "test.action", "articles", "x", json!({}))
            .await;
    }
    let events = service.list_audit_events(100, 0).await.unwrap();
    assert_eq!(events.len(), 50);
    let ids: std::collections::HashSet<_> = events.iter().map(|event| event.id.clone()).collect();
    assert_eq!(ids.len(), 50);
}

/// A translation slug already used by a record beyond the first 10,000 of its type is still
/// refused: the uniqueness check reads every live record, not a capped page.
#[tokio::test]
async fn translation_slug_conflicts_are_found_beyond_ten_thousand_records() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
    fields:
      title: {type: text, required: true, localized: true}
      slug: {type: slug, uses: title, localized: true}
"#,
        )
        .unwrap(),
    );
    let repository: Arc<dyn storage::Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, Arc::clone(&repository) as Arc<dyn Repository>);
    // Ids sort by value, and the record list is ordered by id: this one sorts last.
    let taken = service
        .create_draft_with_id(
            "fffffffffffffffffffffffffffffffe",
            "articles",
            json!({"title": "Taken"}),
        )
        .await
        .unwrap();
    service
        .save_translation(
            &taken.id,
            "pl",
            json!({"title": "Zajety", "slug": "zajety-slug"}),
        )
        .await
        .unwrap();
    for n in 0..10_005 {
        repository
            .create(&storage::CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": format!("Filler {n}")}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
    }
    let second = service
        .create_draft("articles", json!({"title": "Second"}))
        .await
        .unwrap();
    let result = service
        .save_translation(
            &second.id,
            "pl",
            json!({"title": "Drugi", "slug": "zajety-slug"}),
        )
        .await;
    // The uniqueness scan names the locale; the slug claim table words it differently.
    let message = match result {
        Err(ApplicationError::Validation(errors)) => errors
            .first()
            .map(|e| e.message.clone())
            .unwrap_or_default(),
        other => panic!("a slug used beyond the first 10,000 records must conflict: {other:?}"),
    };
    assert!(
        message.contains("in locale 'pl'"),
        "the uniqueness scan must find the conflict itself, got: {message}"
    );
}

/// A publish refused because the record changed since it was read stores no webhook:
/// the delivery row is written with the publish, or not at all.
#[tokio::test]
async fn refused_publish_stores_no_webhook_delivery() {
    let yaml = "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text}\nwebhooks:\n  - name: rebuild\n    url: http://127.0.0.1:9/hook\n    events: [record.published, record.unpublished]\n";
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repository: Arc<dyn storage::Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, Arc::clone(&repository) as Arc<dyn Repository>);
    let draft = service
        .create_draft("articles", json!({"title": "First"}))
        .await
        .unwrap();
    repository
        .update(
            &draft.id,
            &storage::UpdateRecord {
                data: json!({"title": "Second"}),
            },
        )
        .await
        .unwrap();

    assert!(
        service.publish_snapshot(&draft).await.is_err(),
        "publishing the stale read must be refused"
    );
    assert!(
        repository
            .recent_webhook_deliveries(10)
            .await
            .unwrap()
            .is_empty(),
        "a refused publish must not queue a delivery"
    );

    let current = repository.read(&draft.id).await.unwrap().unwrap();
    service.publish_snapshot(&current).await.unwrap();
    assert_eq!(
        repository
            .recent_webhook_deliveries(10)
            .await
            .unwrap()
            .len(),
        1
    );

    assert!(service.unpublish(&draft.id).await.unwrap());
    let queued = repository.recent_webhook_deliveries(10).await.unwrap();
    assert_eq!(queued.len(), 2, "unpublish queues its own delivery");
    assert!(queued.iter().any(|d| d.event == "record.unpublished"));
}

/// A picker finds a record past the first 10,000 of its type: the scan keeps reading
/// pages until the limit is met, instead of stopping at a fixed cap.
#[tokio::test]
async fn picker_options_reach_records_beyond_ten_thousand() {
    let registry = Arc::new(
        Registry::from_yaml(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text}\n",
        )
        .unwrap(),
    );
    let repository: Arc<dyn storage::Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, Arc::clone(&repository) as Arc<dyn Repository>);
    for n in 0..10_005 {
        repository
            .create(&storage::CreateRecord {
                record_type: "articles".into(),
                data: json!({"title": format!("Item {n}")}),
                locale: None,
                base_id: None,
                created_by: None,
            })
            .await
            .unwrap();
    }
    let last = repository.list("articles", 1, 10_004).await.unwrap();
    let last_id = last[0].id.clone();
    let found = service
        .filtered_record_options("articles", &last_id, 5, &serde_json::Map::new())
        .await
        .unwrap();
    assert_eq!(found.len(), 1, "the last record of the type must be found");
    assert_eq!(found[0].id, last_id);
}

/// A PNG whose header claims more pixels than the upload limit is refused before it is
/// stored, so no later decode or crop ever sees it.
#[tokio::test]
async fn pixel_bomb_headers_are_refused_at_upload() {
    let registry = Arc::new(
        Registry::from_yaml(
            "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      title: {type: text}\n",
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let root = std::env::temp_dir().join(format!("seder-pixel-bomb-{}", std::process::id()));
    let service = ContentService::new(
        registry,
        Arc::<storage::sqlite::SqliteRepository>::clone(&repository),
    )
    .with_media_store(MediaStore::new(&root, 1 << 20));
    // 10,000 x 10,000 declared: 100 million pixels, above the 50 million limit.
    let mut bomb = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    bomb.extend_from_slice(&10_000u32.to_be_bytes());
    bomb.extend_from_slice(&10_000u32.to_be_bytes());
    bomb.extend_from_slice(&[8, 2, 0, 0, 0]);
    let Err(ApplicationError::Validation(errors)) = service.upload_media("bomb.png", &bomb).await
    else {
        panic!("a pixel bomb header was accepted");
    };
    assert!(
        errors[0].message.contains("too large"),
        "{}",
        errors[0].message
    );
    let stored = repository.list(MEDIA_TYPE, 10, 0).await.unwrap();
    assert!(stored.is_empty(), "nothing is stored for a refused upload");
    let _ = std::fs::remove_dir_all(&root);
}

/// A stand-in S3 on loopback for media tests: PUT stores, GET returns or 404s, and DELETE
/// can be made to fail with a 500.
struct FakeS3 {
    port: u16,
    objects: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>>,
    fail_delete: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

fn spawn_fake_s3() -> FakeS3 {
    use std::io::{Read, Write};
    use std::sync::atomic::Ordering;
    use std::sync::{atomic::AtomicBool, Arc, Mutex};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let objects = Arc::new(Mutex::new(
        std::collections::HashMap::<String, Vec<u8>>::new(),
    ));
    let fail_delete = Arc::new(AtomicBool::new(false));
    let (objects_for_server, fail_for_server) = (Arc::clone(&objects), Arc::clone(&fail_delete));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let objects = Arc::clone(&objects_for_server);
            let fail = Arc::clone(&fail_for_server);
            std::thread::spawn(move || {
                let mut data = Vec::new();
                let mut chunk = [0u8; 4096];
                let head_end = loop {
                    if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                        break end;
                    }
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => data.extend_from_slice(&chunk[..n]),
                    }
                };
                let head = String::from_utf8_lossy(&data[..head_end]).to_string();
                let mut parts = head.lines().next().unwrap_or_default().split_whitespace();
                let method = parts.next().unwrap_or_default().to_string();
                let path = parts.next().unwrap_or_default().to_string();
                let length = head
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")?
                            .trim()
                            .parse::<usize>()
                            .ok()
                    })
                    .unwrap_or(0);
                while data.len() < head_end + 4 + length {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => data.extend_from_slice(&chunk[..n]),
                    }
                }
                let body = data[head_end + 4..].to_vec();
                // Path style: /<bucket>/<key>
                let key = path
                    .trim_start_matches('/')
                    .split_once('/')
                    .map(|(_, key)| key.to_string())
                    .unwrap_or_default();
                let (status, payload) = match method.as_str() {
                    "PUT" => {
                        objects.lock().unwrap().insert(key, body);
                        ("200 OK", Vec::new())
                    }
                    "GET" => match objects.lock().unwrap().get(&key) {
                        Some(bytes) => ("200 OK", bytes.clone()),
                        None => ("404 Not Found", Vec::new()),
                    },
                    "DELETE" if fail.load(Ordering::SeqCst) => {
                        ("500 Internal Server Error", Vec::new())
                    }
                    "DELETE" => {
                        objects.lock().unwrap().remove(&key);
                        ("204 No Content", Vec::new())
                    }
                    _ => ("405 Method Not Allowed", Vec::new()),
                };
                let mut out = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                )
                .into_bytes();
                out.extend(payload);
                let _ = stream.write_all(&out);
            });
        }
    });
    FakeS3 {
        port,
        objects,
        fail_delete,
    }
}

fn fake_s3_config(port: u16) -> crate::s3::S3Config {
    crate::s3::S3Config {
        endpoint: format!("http://127.0.0.1:{port}"),
        bucket: "b".into(),
        region: "us-east-1".into(),
        access_key_id: "AKIATEST".into(),
        secret_access_key: "secret".into(),
        prefix: String::new(),
        force_path_style: true,
    }
}

fn png_of(width: u32, height: u32, colour: [u8; 4]) -> Vec<u8> {
    let picture = image::RgbaImage::from_fn(width, height, |_, _| image::Rgba(colour));
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(picture)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    png
}

async fn fake_s3_media_service(s3: &FakeS3, root: &std::path::Path) -> ContentService {
    let registry =
        Arc::new(Registry::from_yaml(include_str!("../../../contenttypes.yaml")).unwrap());
    let repository: Arc<dyn storage::Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let store = MediaStore::new(root, 1024 * 1024).with_s3(fake_s3_config(s3.port));
    ContentService::new(registry, repository).with_media_store(store)
}

/// The stored original is replaced in S3 by another image of the same type. Serving it
/// would hand out content the record never had, so the original must not be hydrated.
#[tokio::test]
async fn an_original_with_other_content_is_not_hydrated() {
    let s3 = spawn_fake_s3();
    let root = std::env::temp_dir().join(format!("seder-hydrate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let service = fake_s3_media_service(&s3, &root).await;
    let media = service
        .upload_media("first.png", &png_of(200, 100, [220, 20, 20, 255]))
        .await
        .unwrap();
    let other = png_of(10, 10, [20, 220, 20, 255]);
    s3.objects
        .lock()
        .unwrap()
        .insert(format!("originals/{}.png", media.id), other.clone());
    // Force the next read to go to S3: the local copy is gone.
    let _ = std::fs::remove_dir_all(root.join("originals"));

    let served = service.media_original(&media.id, false).await.unwrap();
    assert!(
        served.is_none(),
        "an original whose content no longer matches the record must not be served"
    );
    assert!(
        !root
            .join("originals")
            .join(format!("{}.png", media.id))
            .exists(),
        "a mismatched original must not be cached locally"
    );
}

/// A failed S3 delete must reach the caller and keep the trashed record, so the purge can
/// be retried. Reporting success while the original remains is the bug this guards.
#[tokio::test]
async fn a_failed_original_delete_keeps_the_trashed_media() {
    let s3 = spawn_fake_s3();
    let root = std::env::temp_dir().join(format!("seder-delete-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let service = fake_s3_media_service(&s3, &root).await;
    let media = service
        .upload_media("gone.png", &png_of(20, 20, [1, 2, 3, 255]))
        .await
        .unwrap();
    service.delete_draft(&media.id).await.unwrap();
    s3.fail_delete
        .store(true, std::sync::atomic::Ordering::SeqCst);

    let result = service.purge_record(&media.id).await;
    assert!(
        result.is_err(),
        "a failed S3 delete must be reported, got {result:?}"
    );
    assert!(
        service.read_trashed(&media.id).await.unwrap().is_some(),
        "the record must stay in the trash so the purge can be retried"
    );
}

/// A PNG whose signature is valid but whose header cannot be read. Upload must refuse it:
/// with no readable size there is no way to apply the pixel budget.
#[tokio::test]
async fn an_image_whose_header_cannot_be_read_is_refused_at_upload() {
    let registry =
        Arc::new(Registry::from_yaml(include_str!("../../../contenttypes.yaml")).unwrap());
    let repository: Arc<dyn storage::Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let root = std::env::temp_dir().join(format!("seder-header-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let service = ContentService::new(registry, repository)
        .with_media_store(MediaStore::new(&root, 1024 * 1024));
    let mut broken = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    broken.extend_from_slice(&[0, 0, 0, 13]);
    broken.extend_from_slice(b"IHD");
    let result = service.upload_media("broken.png", &broken).await;
    assert!(
        result.is_err(),
        "an unreadable image header must be refused, got {result:?}"
    );
}

/// The storage path and the in-memory path must return the same page in the same order, with
/// the same resolved data. Records are published and then edited in the draft, so the storage
/// path must read the published revision. Hidden and fallback fields must keep the in-memory path.
async fn assert_pushdown_matches_memory(repository: Arc<dyn storage::Repository>) {
    use crate::query::{Comparison, Direction, Operator, Predicate, PublishedQuery, Sort};
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  items:
    name: Items
    singular_name: Item
    fields:
      title: {type: text}
      rank: {type: integer}
      score: {type: number}
      active: {type: boolean}
      tags: {type: select, multiple: true, options: {red: Red, green: Green, blue: Blue}}
      headline: {type: text}
      label: {type: text, fallback: headline}
      secret: {type: text}
      day: {type: date}
      at: {type: datetime}
    permissions:
      hidden_from_public: [secret]
"#,
        )
        .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let colours = ["red", "green", "blue"];
    let mut seed: u64 = 42;
    let mut next = move || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        seed >> 33
    };
    for index in 0..300u64 {
        let data = json!({
            "title": format!("Title {}", next() % 25),
            "rank": (next() % 40) as i64,
            "score": (next() % 1000) as f64 / 8.0,
            "active": next() % 2 == 0,
            "tags": colours.iter().copied().filter(|_| next() % 3 == 0).collect::<Vec<_>>(),
            "headline": format!("Headline {}", index % 7),
            "label": if index % 4 == 0 { "" } else { "Label" },
            "secret": format!("s{}", next() % 5),
            "day": format!("2027-{:02}-{:02}", 1 + next() % 12, 1 + next() % 28),
            // Whole and fractional seconds on the same instant, to pin their order.
            "at": if index % 6 == 0 { Value::Null } else {
                json!(format!(
                    "2027-05-01T10:00:0{}{}Z",
                    next() % 3,
                    if next() % 2 == 0 { ".5" } else { "" }
                ))
            },
        });
        let draft = service.create_draft("items", data.clone()).await.unwrap();
        if index % 10 != 9 {
            assert!(service.publish(&draft.id).await.unwrap());
        }
        if index % 5 == 0 {
            // The draft now differs from the published revision; public queries must not see it.
            let mut edited = data;
            edited["title"] = json!("Draft only");
            service.update_draft(&draft.id, edited).await.unwrap();
        }
    }

    struct Case {
        predicates: Vec<Predicate>,
        legacy: Option<Value>,
        sort: Option<(&'static str, Direction)>,
        limit: usize,
        offset: usize,
        pushable: bool,
    }
    let equal = |field: &str, value: Value| Predicate {
        field: field.to_string(),
        operator: Operator::Equal,
        value,
    };
    let range = |field: &str, comparison: Comparison, value: Value| Predicate {
        field: field.to_string(),
        operator: Operator::Compare(comparison),
        value,
    };
    let ranged = |predicates: Vec<Predicate>| Case {
        predicates,
        legacy: None,
        sort: Some(("day", Direction::Ascending)),
        limit: 101,
        offset: 0,
        pushable: true,
    };
    let cases = vec![
        Case {
            predicates: vec![],
            legacy: None,
            sort: None,
            limit: 101,
            offset: 0,
            pushable: true,
        },
        ranged(vec![
            range("day", Comparison::GreaterOrEqual, json!("2027-05-01")),
            range("day", Comparison::Less, json!("2027-06-01")),
        ]),
        ranged(vec![range(
            "day",
            Comparison::LessOrEqual,
            json!("2027-03-15"),
        )]),
        // The bound carries an offset: 12:00:01+02:00 is 10:00:01Z.
        ranged(vec![range(
            "at",
            Comparison::Greater,
            json!("2027-05-01T12:00:01+02:00"),
        )]),
        ranged(vec![range(
            "at",
            Comparison::LessOrEqual,
            json!("2027-05-01T10:00:00.5Z"),
        )]),
        ranged(vec![range("rank", Comparison::Greater, json!(30))]),
        ranged(vec![range("score", Comparison::Less, json!(12.5))]),
        Case {
            predicates: vec![equal("title", json!("Title 3"))],
            legacy: None,
            sort: None,
            limit: 101,
            offset: 0,
            pushable: true,
        },
        Case {
            predicates: vec![equal("active", json!(true))],
            legacy: None,
            sort: Some(("rank", Direction::Descending)),
            limit: 20,
            offset: 5,
            pushable: true,
        },
        Case {
            predicates: vec![],
            legacy: Some(json!({"rank": 7})),
            sort: Some(("title", Direction::Ascending)),
            limit: 101,
            offset: 0,
            pushable: true,
        },
        Case {
            predicates: vec![Predicate {
                field: "tags".to_string(),
                operator: Operator::Contains,
                value: json!("red"),
            }],
            legacy: None,
            sort: Some(("score", Direction::Descending)),
            limit: 50,
            offset: 0,
            pushable: true,
        },
        Case {
            predicates: vec![],
            legacy: None,
            sort: Some(("rank", Direction::Ascending)),
            limit: 101,
            offset: 100,
            pushable: true,
        },
        Case {
            predicates: vec![],
            legacy: None,
            sort: Some(("score", Direction::Descending)),
            limit: 101,
            offset: 0,
            pushable: true,
        },
        Case {
            predicates: vec![],
            legacy: None,
            sort: Some(("active", Direction::Ascending)),
            limit: 101,
            offset: 0,
            pushable: true,
        },
        Case {
            predicates: vec![],
            legacy: Some(json!({"rank": "7"})),
            sort: None,
            limit: 101,
            offset: 0,
            pushable: false,
        },
        Case {
            predicates: vec![equal("secret", json!("s1"))],
            legacy: None,
            sort: None,
            limit: 101,
            offset: 0,
            pushable: true,
        },
        Case {
            predicates: vec![],
            legacy: None,
            sort: Some(("secret", Direction::Descending)),
            limit: 101,
            offset: 0,
            pushable: true,
        },
        Case {
            predicates: vec![],
            legacy: None,
            sort: Some(("label", Direction::Ascending)),
            limit: 101,
            offset: 0,
            pushable: false,
        },
    ];
    let items = service.registry.get_type("items").unwrap().clone();
    for (number, case) in cases.iter().enumerate() {
        let legacy_map = case
            .legacy
            .as_ref()
            .and_then(|value| value.as_object().cloned());
        let sort = case.sort.as_ref().map(|(field, direction)| Sort {
            field,
            direction: *direction,
        });
        let query = || PublishedQuery {
            legacy_filter: case.legacy.as_ref(),
            predicates: &case.predicates,
            locale: None,
            references_id: None,
            sort: sort.as_ref().map(|s| Sort {
                field: s.field,
                direction: s.direction,
            }),
            limit: case.limit,
            offset: case.offset,
        };
        let chosen =
            crate::service::read::plain_select(&items, &query(), legacy_map.as_ref(), None);
        assert_eq!(
            chosen.is_some(),
            case.pushable,
            "case {number}: wrong choice of storage path"
        );
        let pushed = service
            .query_published_with("items", query(), true)
            .await
            .unwrap();
        let in_memory = service
            .query_published_with("items", query(), false)
            .await
            .unwrap();
        let pushed: Vec<_> = pushed
            .into_iter()
            .map(|r| (r.record.id, r.record.data))
            .collect();
        let in_memory: Vec<_> = in_memory
            .into_iter()
            .map(|r| (r.record.id, r.record.data))
            .collect();
        assert_eq!(pushed, in_memory, "case {number}: pages differ");
        // Seeded records are far below the fetch cap, so one unpaged query counts them.
        let unpaged = PublishedQuery {
            limit: 1000,
            offset: 0,
            sort: None,
            ..query()
        };
        let matches = service
            .query_published_capped_for_test("items", unpaged)
            .await;
        for pushdown in [true, false] {
            let total = service
                .count_published_with("items", query(), pushdown)
                .await
                .unwrap();
            assert_eq!(total, matches, "case {number}: pushdown={pushdown}");
        }
        // A condition on a hidden field matches nothing by design, so only other cases must have rows.
        let hidden_condition = case.predicates.iter().any(|p| p.field == "secret");
        if case.pushable && !hidden_condition {
            assert!(
                !pushed.is_empty(),
                "case {number} matched nothing; the comparison is empty"
            );
        }
    }
    // Both paths could agree on a wrong answer, so pin what a range returns.
    let may = [
        range("day", Comparison::GreaterOrEqual, json!("2027-05-01")),
        range("day", Comparison::Less, json!("2027-06-01")),
    ];
    let after = [range(
        "at",
        Comparison::Greater,
        json!("2027-05-01T10:00:01Z"),
    )];
    for (predicates, matches) in [
        (
            &may[..],
            (|data: &Value| data["day"].as_str().unwrap().starts_with("2027-05"))
                as fn(&Value) -> bool,
        ),
        (&after[..], |data: &Value| {
            matches!(
                data["at"].as_str(),
                Some("2027-05-01T10:00:01.5Z" | "2027-05-01T10:00:02Z" | "2027-05-01T10:00:02.5Z")
            )
        }),
    ] {
        let found = service
            .query_published_with(
                "items",
                PublishedQuery {
                    legacy_filter: None,
                    predicates,
                    locale: None,
                    references_id: None,
                    sort: None,
                    limit: 1000,
                    offset: 0,
                },
                true,
            )
            .await
            .unwrap();
        assert!(!found.is_empty());
        assert!(found.iter().all(|r| matches(&r.record.data)));
    }
    let refused = PublishedQuery {
        legacy_filter: None,
        predicates: &[range("title", Comparison::Greater, json!("a"))],
        locale: None,
        references_id: None,
        sort: None,
        limit: 10,
        offset: 0,
    };
    assert!(service
        .query_published_with("items", refused, true)
        .await
        .is_err());

    // Drafts edited after publication are not public: the title only the draft has matches nothing.
    let draft_only = PublishedQuery {
        legacy_filter: None,
        predicates: &[equal("title", json!("Draft only"))],
        locale: None,
        references_id: None,
        sort: None,
        limit: 101,
        offset: 0,
    };
    let seen = service
        .query_published_with("items", draft_only, true)
        .await
        .unwrap();
    assert!(
        seen.is_empty(),
        "an unpublished draft edit leaked into public queries"
    );
}

#[tokio::test]
async fn pushed_down_published_queries_match_the_in_memory_path() {
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    assert_pushdown_matches_memory(repository).await;
}

/// The same comparison against PostgreSQL, whose SQL differs from SQLite's. Runs with
/// `DATABASE_URL` set, as the storage PostgreSQL tests do.
#[tokio::test]
#[ignore = "requires PostgreSQL; run DATABASE_URL=... cargo test -p application -- --ignored"]
async fn pushed_down_published_queries_match_the_in_memory_path_on_postgres() {
    let connection = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        "host=localhost user=postgres password=postgres dbname=seder_test".to_string()
    });
    let repository = Arc::new(
        storage::postgres::PostgresRepository::connect(&connection)
            .await
            .unwrap(),
    );
    assert_pushdown_matches_memory(repository).await;
}

/// Benchmark, not a gate: one page of a filtered, sorted list over 100,000 published records.
/// The storage path returns only the page; the in-memory path loads every record of the type.
#[tokio::test]
#[ignore = "benchmark: creates 100,000 records; run cargo test -p application -- --ignored --nocapture one_hundred_thousand"]
async fn one_hundred_thousand_published_records_page_without_loading_the_type() {
    use crate::query::{Direction, Operator, Predicate, PublishedQuery, Sort};
    use std::time::Instant;
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  items:
    name: Items
    singular_name: Item
    fields:
      title: {type: text}
      rank: {type: integer}
      active: {type: boolean}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    // Seeded through the repository: the service's per-write work is not what this measures.
    let started = Instant::now();
    for index in 0..100_000i64 {
        let created = storage::ContentRepository::create(
            &*repository,
            &storage::CreateRecord {
                record_type: "items".to_string(),
                data: json!({"title": format!("Item {index}"), "rank": (index * 7919) % 100_003, "active": index % 3 != 0}),
                locale: None,
                base_id: None,
                created_by: None,
            },
        )
        .await
        .unwrap();
        assert!(
            storage::ContentRepository::publish(&*repository, &created.id)
                .await
                .unwrap()
        );
        if index % 10_000 == 9_999 {
            println!("{} records in {:?}", index + 1, started.elapsed());
        }
    }
    let service = ContentService::new(registry, repository);
    println!(
        "created 100,000 published records in {:?}",
        started.elapsed()
    );

    let predicates = [Predicate {
        field: "active".to_string(),
        operator: Operator::Equal,
        value: json!(true),
    }];
    let sort = Sort {
        field: "rank",
        direction: Direction::Descending,
    };
    let query = || PublishedQuery {
        legacy_filter: None,
        predicates: &predicates,
        locale: None,
        references_id: None,
        sort: Some(Sort {
            field: sort.field,
            direction: Direction::Descending,
        }),
        limit: 101,
        offset: 0,
    };
    let mut pushed_best = std::time::Duration::MAX;
    let mut pushed = Vec::new();
    for _ in 0..5 {
        let started = Instant::now();
        pushed = service
            .query_published_with("items", query(), true)
            .await
            .unwrap();
        pushed_best = pushed_best.min(started.elapsed());
    }
    let started = Instant::now();
    let in_memory = service
        .query_published_with("items", query(), false)
        .await
        .unwrap();
    let in_memory_time = started.elapsed();
    println!("storage path, one page of 101: best of 5 = {pushed_best:?}");
    println!("in-memory path, same page: {in_memory_time:?}");
    assert_eq!(
        pushed.len(),
        101,
        "the storage path must return one page only"
    );
    let ids =
        |rows: &[ResolvedRecord]| rows.iter().map(|r| r.record.id.clone()).collect::<Vec<_>>();
    assert_eq!(
        ids(&pushed),
        ids(&in_memory),
        "pages differ at 100,000 records"
    );
}

/// Every published record of a type is returned, not only the first query page.
#[tokio::test]
async fn all_published_lists_every_record_past_the_query_page() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  items:
    name: Items
    singular_name: Item
    fields:
      title: {type: text}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    for index in 0..250 {
        let draft = service
            .create_draft("items", json!({"title": format!("Item {index}")}))
            .await
            .unwrap();
        assert!(service.publish(&draft.id).await.unwrap());
    }
    let all = service.all_published("items").await.unwrap();
    assert_eq!(all.len(), 250, "records past the first page were dropped");
    let mut ids: Vec<_> = all.iter().map(|r| r.record.id.clone()).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 250, "a record was listed twice");
}

/// A reference from a draft past the first 200 drafts of its type is still listed as a use.
#[tokio::test]
async fn references_from_records_beyond_the_first_page_are_listed() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  authors:
    name: Authors
    singular_name: Author
    fields:
      name: {type: text}
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
      author: {type: relation, to: authors}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let author = service
        .create_draft("authors", json!({"name": "Ada"}))
        .await
        .unwrap();
    for index in 0..250 {
        let mut data = json!({"title": format!("Article {index}")});
        if index == 230 {
            data["author"] = json!(author.id);
        }
        service.create_draft("articles", data).await.unwrap();
    }
    let found = service
        .referencing_records("authors", &author.id)
        .await
        .unwrap();
    assert_eq!(
        found.len(),
        1,
        "the reference from article 231 was not listed"
    );
    assert_eq!(found[0].1, "author");
}

/// Published ids that reference `target`, from the pushed-down path or the in-memory path.
async fn referencing_published(
    service: &ContentService,
    target: &str,
    pushdown: bool,
) -> Vec<String> {
    let mut ids: Vec<String> = service
        .query_published_with(
            "articles",
            crate::query::PublishedQuery {
                legacy_filter: None,
                predicates: &[],
                locale: None,
                references_id: Some(target),
                sort: None,
                limit: 100,
                offset: 0,
            },
            pushdown,
        )
        .await
        .unwrap()
        .into_iter()
        .map(|resolved| resolved.record.id)
        .collect();
    ids.sort();
    ids
}

/// The reference filter answered from the index lists what the in-memory path lists, and it
/// follows publication: a draft edit counts only once published.
#[tokio::test]
async fn reference_filter_is_pushed_down_and_follows_publication() {
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    reference_filter_follows_publication(repository).await;
}

/// The same check on PostgreSQL, where the reference index is read through its own query.
#[tokio::test]
#[ignore = "requires PostgreSQL; run DATABASE_URL=... cargo test -p application -- --ignored"]
async fn reference_filter_is_pushed_down_and_follows_publication_on_postgres() {
    let connection = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
        "host=localhost user=postgres password=postgres dbname=seder_test".to_string()
    });
    let repository = Arc::new(
        storage::postgres::PostgresRepository::connect(&connection)
            .await
            .unwrap(),
    );
    reference_filter_follows_publication(repository).await;
}

async fn reference_filter_follows_publication(repository: Arc<dyn storage::Repository>) {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  authors:
    name: Authors
    singular_name: Author
    fields:
      name: {type: text}
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
      author: {type: relation, to: authors}
"#,
        )
        .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let ada = service
        .create_draft("authors", json!({"name": "Ada"}))
        .await
        .unwrap();
    let bob = service
        .create_draft("authors", json!({"name": "Bob"}))
        .await
        .unwrap();
    let first = service
        .create_draft("articles", json!({"title": "First", "author": ada.id}))
        .await
        .unwrap();
    let second = service
        .create_draft("articles", json!({"title": "Second", "author": bob.id}))
        .await
        .unwrap();
    // Left as a draft: must not be listed for anyone.
    service
        .create_draft("articles", json!({"title": "Third", "author": ada.id}))
        .await
        .unwrap();
    for id in [&ada.id, &bob.id, &first.id, &second.id] {
        assert!(service.publish(id).await.unwrap());
    }

    assert_eq!(
        referencing_published(&service, &ada.id, true).await,
        vec![first.id.clone()]
    );
    assert_eq!(
        referencing_published(&service, &ada.id, true).await,
        referencing_published(&service, &ada.id, false).await,
    );

    // A draft edit moves the reference, but the published list keeps the old answer.
    service
        .update_draft(&first.id, json!({"title": "First", "author": bob.id}))
        .await
        .unwrap();
    assert_eq!(
        referencing_published(&service, &ada.id, true).await,
        vec![first.id.clone()],
        "an unpublished edit must not change the published answer"
    );

    assert!(service.publish(&first.id).await.unwrap());
    assert!(referencing_published(&service, &ada.id, true)
        .await
        .is_empty());
    let mut both = vec![first.id.clone(), second.id.clone()];
    both.sort();
    assert_eq!(referencing_published(&service, &bob.id, true).await, both);
    assert_eq!(
        referencing_published(&service, &bob.id, true).await,
        referencing_published(&service, &bob.id, false).await,
    );
}

/// A relation in a hidden field is not visible to the public, so no published record is listed
/// for it, whichever path answers.
#[tokio::test]
async fn reference_filter_ignores_relations_in_hidden_fields() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  authors:
    name: Authors
    singular_name: Author
    fields:
      name: {type: text}
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
      editor: {type: relation, to: authors}
    permissions:
      hidden_from_public: [editor]
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repository);
    let ada = service
        .create_draft("authors", json!({"name": "Ada"}))
        .await
        .unwrap();
    let article = service
        .create_draft("articles", json!({"title": "Hidden", "editor": ada.id}))
        .await
        .unwrap();
    assert!(service.publish(&ada.id).await.unwrap());
    assert!(service.publish(&article.id).await.unwrap());

    assert!(referencing_published(&service, &ada.id, true)
        .await
        .is_empty());
    assert!(referencing_published(&service, &ada.id, false)
        .await
        .is_empty());
}

#[tokio::test]
async fn verify_store_passes_on_clean_store_with_relations_media_translations_and_trash() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
locales:
  default: en
  supported: [en, pl]
collections:
  authors:
    name: Authors
    singular_name: Author
    fields:
      name: {type: text, required: true, searchable: true}
  articles:
    name: Articles
    singular_name: Article
    localisation: {mode: fields}
    fields:
      title: {type: text, required: true, localized: true, searchable: true}
      slug: {type: slug, uses: title, localized: true}
      author: {type: relation, to: authors}
      cover: {type: image}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let media_dir = std::env::temp_dir().join(format!("seder-verify-media-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&media_dir);
    let store = crate::media::MediaStore::new(&media_dir, 1024 * 1024);
    let service = ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repository) as Arc<dyn Repository>,
    )
    .with_media_store(store);

    let author = service
        .create_draft("authors", json!({"name": "Ada"}))
        .await
        .unwrap();
    assert!(service.publish(&author.id).await.unwrap());

    // Minimal valid 1x1 PNG bytes.
    let png: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];
    let cover = service.upload_media("cover.png", png).await.unwrap();

    let article = service
        .create_draft(
            "articles",
            json!({
                "title": "Harbour notes",
                "author": author.id,
                "cover": cover.id
            }),
        )
        .await
        .unwrap();
    assert!(service.publish(&article.id).await.unwrap());
    service
        .save_translation(
            &article.id,
            "pl",
            json!({"title": "Notatki portowe", "slug": "notatki-portowe"}),
        )
        .await
        .unwrap();
    assert!(service
        .publish_translation(&article.id, "pl")
        .await
        .unwrap());

    // A trashed record with a translated slug keeps its translation draft claim; verify accepts it.
    let binned = service
        .create_draft("articles", json!({"title": "Temporary"}))
        .await
        .unwrap();
    service
        .save_translation(
            &binned.id,
            "pl",
            json!({"title": "Tymczasowy", "slug": "tymczasowy"}),
        )
        .await
        .unwrap();
    assert!(service.delete_draft(&binned.id).await.unwrap());

    let report = service.verify_store().await.unwrap();
    assert!(report.is_ok(), "unexpected issues: {:?}", report.issues);
    assert_eq!(report.summary.records_checked, 3);
    assert_eq!(report.summary.published_checked, 3);
    assert_eq!(report.summary.translations_checked, 1);
    assert_eq!(report.to_json()["ok"], json!(true));
    // Verification is strictly read-only: no schema metadata was created.
    assert!(repository
        .get_metadata("schema_hash")
        .await
        .unwrap()
        .is_none());

    let _ = std::fs::remove_dir_all(&media_dir);
}

#[tokio::test]
async fn verify_store_detects_schema_slug_relation_media_and_search_drift() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  authors:
    name: Authors
    singular_name: Author
    fields:
      name: {type: text, required: true, searchable: true}
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true, searchable: true}
      slug: {type: slug, uses: title}
      author: {type: relation, to: authors}
      cover: {type: image}
"#,
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repository) as Arc<dyn Repository>,
    );

    // 1. Live record of a type absent from the schema.
    repository
        .create(&CreateRecord {
            record_type: "legacy".into(),
            data: json!({"title": "Old"}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();

    // 2. Record bypassing service validation: missing required title, dangling relation & media,
    //    no slug claim, and no search index row.
    let broken = repository
        .create(&CreateRecord {
            record_type: "articles".into(),
            data: json!({
                "slug": "unclaimed-slug",
                "author": "missing-author",
                "cover": "missing-media"
            }),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();

    // 3. Orphaned search row for a nonexistent record.
    repository
        .upsert_search_document(
            "ghost-id",
            "articles",
            SearchScope::Draft,
            "",
            "Ghost",
            "Ghost",
        )
        .await
        .unwrap();

    let report = service.verify_store().await.unwrap();
    assert!(!report.is_ok());
    assert!(
        !report.issues_in(VerificationCategory::Schema).is_empty(),
        "expected schema issues, got {:?}",
        report.issues
    );
    assert!(
        report
            .issues_in(VerificationCategory::Slugs)
            .iter()
            .any(|i| i.record_id.as_deref() == Some(broken.id.as_str())
                && i.message.contains("missing")),
        "expected missing slug claim issue, got {:?}",
        report.issues
    );
    assert!(
        report
            .issues_in(VerificationCategory::Relations)
            .iter()
            .any(|i| i.message.contains("missing-author")),
        "expected relation issue, got {:?}",
        report.issues
    );
    assert!(
        report
            .issues_in(VerificationCategory::Media)
            .iter()
            .any(|i| i.message.contains("missing-media")),
        "expected media issue, got {:?}",
        report.issues
    );
    assert!(
        report
            .issues_in(VerificationCategory::Search)
            .iter()
            .any(|i| i.record_id.as_deref() == Some("ghost-id") && i.message.contains("orphaned")),
        "expected orphaned search issue, got {:?}",
        report.issues
    );
    assert!(
        report
            .issues_in(VerificationCategory::Search)
            .iter()
            .any(|i| i.record_id.as_deref() == Some(broken.id.as_str())
                && i.message.contains("missing")),
        "expected missing search issue, got {:?}",
        report.issues
    );
}

#[tokio::test]
async fn reindex_search_purges_orphaned_search_rows_so_verify_passes() {
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
      slug:
        type: slug
        required: true
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, Arc::clone(&repository) as Arc<dyn Repository>);

    let article = service
        .create_draft("articles", json!({ "title": "Live", "slug": "live" }))
        .await
        .unwrap();
    service.publish(&article.id).await.unwrap();

    // Inject an orphaned search row for a nonexistent record.
    repository
        .upsert_search_document(
            "ghost-orphan",
            "articles",
            SearchScope::Draft,
            "",
            "Ghost",
            "Ghost",
        )
        .await
        .unwrap();

    let before = service.verify_store().await.unwrap();
    assert!(!before.is_ok());
    assert!(before
        .issues_in(VerificationCategory::Search)
        .iter()
        .any(|i| i.record_id.as_deref() == Some("ghost-orphan") && i.message.contains("orphaned")));

    service.reindex_search().await.unwrap();

    let after = service.verify_store().await.unwrap();
    assert!(
        after.is_ok(),
        "verify_store must pass after reindex_search purges orphaned rows: {:?}",
        after.issues
    );
}

#[tokio::test]
async fn search_page_preserves_deterministic_tiebreak_and_accurate_has_next_after_filtering() {
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
      body:
        type: text
        searchable: true
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, Arc::clone(&repository) as Arc<dyn Repository>);

    // Create 60 identical-rank published articles (beyond the old 50-row search clamp).
    let mut ids = Vec::new();
    for _ in 0..60 {
        let rec = service
            .create_draft(
                "articles",
                json!({ "title": "Identical Rank", "body": "uniformsearchtoken" }),
            )
            .await
            .unwrap();
        assert!(service.publish(&rec.id).await.unwrap());
        ids.push(rec.id);
    }
    ids.sort();

    // Inject 3 orphaned search entries that sort before real UUIDs and must be filtered out
    // without causing short pages or a false `has_next: false`.
    for ghost in ["000-ghost-1", "000-ghost-2", "000-ghost-3"] {
        repository
            .upsert_search_document(
                ghost,
                "articles",
                SearchScope::Published,
                "",
                "Identical Rank",
                "uniformsearchtoken",
            )
            .await
            .unwrap();
    }

    let p0 = service
        .search_page(
            "uniformsearchtoken",
            Some("articles"),
            None,
            SearchScope::Published,
            false,
            2,
            0,
        )
        .await
        .unwrap();
    assert_eq!(p0.results.len(), 2);
    assert!(p0.has_next, "has_next must stay true after skipping ghosts");
    assert_eq!(
        p0.results.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        vec![ids[0].as_str(), ids[1].as_str()]
    );

    let p_deep = service
        .search_page(
            "uniformsearchtoken",
            Some("articles"),
            None,
            SearchScope::Published,
            false,
            5,
            52,
        )
        .await
        .unwrap();
    assert_eq!(p_deep.results.len(), 5, "offset > 50 must not be truncated");
    assert!(p_deep.has_next, "3 items remain after offset 52 + limit 5");
    assert_eq!(
        p_deep
            .results
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        ids[52..57].iter().map(String::as_str).collect::<Vec<_>>()
    );

    let p_last = service
        .search_page(
            "uniformsearchtoken",
            Some("articles"),
            None,
            SearchScope::Published,
            false,
            5,
            57,
        )
        .await
        .unwrap();
    assert_eq!(p_last.results.len(), 3);
    assert!(!p_last.has_next);
}

#[tokio::test]
async fn pushdown_and_in_memory_match_on_null_fields_and_numeric_equality() {
    use crate::query::{Direction, Operator, Predicate, PublishedQuery, Sort};

    let yaml = r#"
collections:
  items:
    name: Items
    singular_name: Item
    fields:
      title: { type: text, required: true }
      score: { type: number }
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, Arc::clone(&repository) as Arc<dyn Repository>);

    let int_one = service
        .create_draft("items", json!({ "title": "Int One", "score": 1 }))
        .await
        .unwrap();
    let float_one = service
        .create_draft("items", json!({ "title": "Float One", "score": 1.0 }))
        .await
        .unwrap();
    let explicit_null = service
        .create_draft("items", json!({ "title": "Null Score", "score": null }))
        .await
        .unwrap();
    let missing = service
        .create_draft("items", json!({ "title": "Missing Score" }))
        .await
        .unwrap();
    for id in [&int_one.id, &float_one.id, &explicit_null.id, &missing.id] {
        assert!(service.publish(id).await.unwrap());
    }

    // 1. Numeric equality: `1 == 1.0` on both pushed-down and in-memory paths.
    for target in [json!(1), json!(1.0)] {
        let predicate = [Predicate {
            field: "score".into(),
            operator: Operator::Equal,
            value: target,
        }];
        let pushed: Vec<String> = service
            .query_published_with(
                "items",
                PublishedQuery {
                    legacy_filter: None,
                    predicates: &predicate,
                    locale: None,
                    references_id: None,
                    sort: None,
                    limit: 10,
                    offset: 0,
                },
                true,
            )
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.record.id)
            .collect();
        let mem: Vec<String> = service
            .query_published_with(
                "items",
                PublishedQuery {
                    legacy_filter: None,
                    predicates: &predicate,
                    locale: None,
                    references_id: None,
                    sort: None,
                    limit: 10,
                    offset: 0,
                },
                false,
            )
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.record.id)
            .collect();
        assert_eq!(pushed.len(), 2, "both 1 and 1.0 must match");
        assert_eq!(pushed, mem, "pushdown and in-memory must agree on 1 == 1.0");
    }

    // 2. Sorting with explicit `null` vs missing field must agree between pushdown and in-memory.
    for direction in [Direction::Ascending, Direction::Descending] {
        let pushed: Vec<String> = service
            .query_published_with(
                "items",
                PublishedQuery {
                    legacy_filter: None,
                    predicates: &[],
                    locale: None,
                    references_id: None,
                    sort: Some(Sort {
                        field: "score",
                        direction,
                    }),
                    limit: 10,
                    offset: 0,
                },
                true,
            )
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.record.id)
            .collect();
        let mem: Vec<String> = service
            .query_published_with(
                "items",
                PublishedQuery {
                    legacy_filter: None,
                    predicates: &[],
                    locale: None,
                    references_id: None,
                    sort: Some(Sort {
                        field: "score",
                        direction,
                    }),
                    limit: 10,
                    offset: 0,
                },
                false,
            )
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.record.id)
            .collect();
        assert_eq!(
            pushed, mem,
            "pushdown and in-memory must sort null identically to missing"
        );
    }

    // 3. Filtering on `{"score": null}` treats missing fields identically to explicit `null`.
    let null_filter = json!({ "score": null });
    let null_rows: Vec<String> = service
        .query_published_with(
            "items",
            PublishedQuery {
                legacy_filter: Some(&null_filter),
                predicates: &[],
                locale: None,
                references_id: None,
                sort: None,
                limit: 10,
                offset: 0,
            },
            false,
        )
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.record.id)
        .collect();
    assert_eq!(
        null_rows.len(),
        2,
        "null filter must match both explicit null and missing field"
    );
}

#[tokio::test]
async fn epic3_scheduler_rejection_audit_duplicate_translation_and_media_webhook() {
    let yaml = r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    workflow: approval
    localisation:
      mode: document
    fields:
      title: { type: text, required: true }
      slug: { type: slug, required: true }
webhooks:
  - name: site_hook
    url: https://hooks.example.test/all
    events: [record.published, translation.published]
    secret: test-secret
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let media_dir = std::env::temp_dir().join(format!("seder-epic3-media-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&media_dir);
    let service = ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repository) as Arc<dyn Repository>,
    )
    .with_media_store(crate::media::MediaStore::new(&media_dir, 1024 * 1024));

    // 1. Scheduler batch with one unapproved record (permanent rejection) and one approved
    // record: both are processed, healthy record publishes, rejected record logs an audit row.
    let unapproved = service
        .create_draft("articles", json!({ "title": "Blocked", "slug": "blocked" }))
        .await
        .unwrap();
    let approved = service
        .create_draft(
            "articles",
            json!({ "title": "Approved", "slug": "approved" }),
        )
        .await
        .unwrap();
    // Approve both records to schedule them, then withdraw approval on the first so it hits
    // a permanent `ReviewRequired` rejection at apply time while the second still publishes.
    for rec in [&unapproved, &approved] {
        service.request_review(&rec.id, "alice").await.unwrap();
        service
            .decide_review(&rec.id, crate::ReviewDecision::Approve, "bob", None)
            .await
            .unwrap();
        service
            .change_schedule(
                &rec.id,
                storage::ScheduleChange {
                    version: 0,
                    revision: rec.revision,
                    publish_at: Some(100),
                    unpublish_at: None,
                },
                50,
            )
            .await
            .unwrap();
    }
    repository
        .set_review_state(
            &storage::ReviewState {
                record_id: unapproved.id.clone(),
                revision: unapproved.revision,
                status: storage::ReviewStatus::InReview,
                requested_by: Some("alice".into()),
                decided_by: None,
                note: None,
                updated_at: "60".into(),
            },
            Vec::new(),
        )
        .await
        .unwrap();

    service.apply_due_schedules(200).await.unwrap();
    assert!(service.public_record(&approved.id).await.unwrap().is_some());
    assert!(service
        .public_record(&unapproved.id)
        .await
        .unwrap()
        .is_none());
    let audits = repository.list_audit_events(20, 0).await.unwrap();
    assert!(
        audits.iter().any(|e| e.action == "scheduled.rejected"
            && e.actor_username == "scheduler"
            && e.resource_id == unapproved.id),
        "permanent schedule rejection must write scheduled.rejected audit row: {audits:?}"
    );

    // 2. Republishing an already-live translation revision must not enqueue a duplicate webhook.
    service
        .save_translation(
            &approved.id,
            "pl",
            json!({ "title": "Zatwierdzony", "slug": "zatwierdzony" }),
        )
        .await
        .unwrap();
    service.request_review(&approved.id, "alice").await.unwrap();
    service
        .decide_review(&approved.id, crate::ReviewDecision::Approve, "bob", None)
        .await
        .unwrap();
    assert!(service
        .publish_translation(&approved.id, "pl")
        .await
        .unwrap());
    let before_dup = repository
        .recent_webhook_deliveries(50)
        .await
        .unwrap()
        .into_iter()
        .filter(|d| d.event == "translation.published")
        .count();
    assert_eq!(before_dup, 1);
    assert!(service
        .publish_translation(&approved.id, "pl")
        .await
        .unwrap());
    let after_dup = repository
        .recent_webhook_deliveries(50)
        .await
        .unwrap()
        .into_iter()
        .filter(|d| d.event == "translation.published")
        .count();
    assert_eq!(
        after_dup, 1,
        "republishing unchanged translation revision must not enqueue duplicate webhook"
    );

    // 3. Uploading media publishes through the transactional outbox so matching webhooks fire.
    let uploaded = service
        .upload_media("hello.txt", b"hello world")
        .await
        .unwrap();
    let media_hooks: Vec<_> = repository
        .recent_webhook_deliveries(50)
        .await
        .unwrap()
        .into_iter()
        .filter(|d| d.subject.as_deref() == Some(uploaded.id.as_str()))
        .collect();
    assert_eq!(
        media_hooks.len(),
        1,
        "media upload publication must enqueue matching record.published webhook"
    );
    let _ = std::fs::remove_dir_all(&media_dir);
}

/// Regression test (`seder-a7k`): `create_draft` with auto-generated slugs must scale
/// linearly (using indexed `slug_claims` lookups) instead of scanning the entire collection
/// quadratically.
#[tokio::test]
async fn create_draft_scales_linearly_with_generated_slugs() {
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: { type: text, required: true }
      slug: { type: slug, uses: title }
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repo: Arc<dyn Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(registry, repo);

    let start = std::time::Instant::now();
    for i in 0..1_000usize {
        let created = service
            .create_draft(
                "articles",
                json!({ "title": format!("Linear Article {i}") }),
            )
            .await
            .unwrap();
        assert_eq!(created.data["slug"], format!("linear-article-{i}"));
    }
    let elapsed = start.elapsed();
    assert!(
        elapsed.as_secs() < 15,
        "1000 create_draft calls with generated slugs must stay linear, took {elapsed:?}"
    );

    // Duplicate title still disambiguates via indexed slug_claims lookups.
    let dup = service
        .create_draft("articles", json!({ "title": "Linear Article 500" }))
        .await
        .unwrap();
    assert_eq!(dup.data["slug"], "linear-article-500-2");
}

/// Whole-type reads take several storage pages: none may be skipped or repeated, for a plain
/// type and a localised one.
#[tokio::test]
async fn whole_type_reads_cover_every_page() {
    let registry = Arc::new(
        Registry::from_yaml(
            r"
locales:
  default: en
  supported: [en, pl]
collections:
  plain:
    name: Plain
    singular_name: Plain
    fields:
      title: {type: text}
  localised:
    name: Localised
    singular_name: Localised
    localisation: {mode: fields}
    fields:
      title: {type: text, localized: true}
",
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(
        Arc::clone(&registry),
        Arc::<storage::sqlite::SqliteRepository>::clone(&repository),
    );
    for kind in ["plain", "localised"] {
        let record = storage::CreateRecord {
            record_type: kind.to_string(),
            data: json!({"title": "t"}),
            locale: None,
            base_id: None,
            created_by: None,
        };
        let mut ids = Vec::new();
        for _ in 0..1001 {
            let id = storage::ContentRepository::create(&*repository, &record)
                .await
                .unwrap()
                .id;
            assert!(storage::ContentRepository::publish(&*repository, &id)
                .await
                .unwrap());
            ids.push(id);
        }
        ids.sort();
        for published in [false, true] {
            let read: Vec<_> = service
                .all_records(kind, published)
                .await
                .unwrap()
                .into_iter()
                .map(|record| record.id)
                .collect();
            assert_eq!(read, ids, "{kind}, published: {published}");
        }
        let listed: Vec<_> = service
            .all_published(kind)
            .await
            .unwrap()
            .into_iter()
            .map(|resolved| resolved.record.id)
            .collect();
        assert_eq!(listed, ids, "{kind}");
    }
}

/// Storage pages a localised type only where that equals resolving the whole type first.
#[tokio::test]
async fn localised_pages_from_storage_match_resolving_the_whole_type() {
    use crate::query::{Direction, Operator, Predicate, PublishedQuery, Sort};
    let registry = Arc::new(
        Registry::from_yaml(
            r"
locales:
  default: en
  supported: [en, pl]
  fallbacks: {pl: [en]}
collections:
  fields:
    name: Fields
    singular_name: Field
    localisation: {mode: fields, public_fallback: chain}
    fields:
      title: {type: text, localized: true}
      rank: {type: integer}
  document:
    name: Document
    singular_name: Document
    localisation: {mode: document, public_fallback: chain}
    fields:
      title: {type: text}
      rank: {type: integer}
",
        )
        .unwrap(),
    );
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = ContentService::new(Arc::clone(&registry), repository);
    for kind in ["fields", "document"] {
        for index in 0..30_i64 {
            // Every seventh base has no title; every fifth record stays unpublished.
            let mut data = json!({"rank": index % 4});
            if index % 7 != 0 {
                data["title"] = json!(format!("T{}", index % 6));
            }
            let id = service.create_draft(kind, data).await.unwrap().id;
            if index % 5 != 4 {
                assert!(service.publish(&id).await.unwrap());
            }
            if index % 3 == 0 {
                let mut translation = json!({"title": format!("P{}", index % 6)});
                if kind == "document" {
                    translation["rank"] = json!(index % 4);
                }
                service
                    .save_translation(&id, "pl", translation)
                    .await
                    .unwrap();
                assert!(service.publish_translation(&id, "pl").await.unwrap());
            }
        }
    }
    let equals = |field: &str, value: Value| Predicate {
        field: field.to_string(),
        operator: Operator::Equal,
        value,
    };
    let filters = [
        vec![],
        vec![equals("rank", json!(2))],
        vec![equals("title", json!("T1"))],
    ];
    let sorts = [None, Some("rank"), Some("title")];
    for kind in ["fields", "document"] {
        let definition = registry.get_type(kind).unwrap();
        for locale in [None, Some("en"), Some("pl")] {
            for (filter, predicates) in filters.iter().enumerate() {
                for sort in sorts {
                    for (limit, offset) in [(100, 0), (4, 3), (0, 0)] {
                        let query = || PublishedQuery {
                            legacy_filter: None,
                            predicates,
                            locale,
                            references_id: None,
                            sort: sort.map(|field| Sort {
                                field,
                                direction: Direction::Descending,
                            }),
                            limit,
                            offset,
                        };
                        let case =
                            format!("{kind} {locale:?} filter {filter} {sort:?} {limit} {offset}");
                        let paged = service
                            .query_published_with(kind, query(), true)
                            .await
                            .unwrap();
                        let resolved = service
                            .query_published_with(kind, query(), false)
                            .await
                            .unwrap();
                        assert_eq!(format!("{paged:?}"), format!("{resolved:?}"), "{case}");

                        let by_storage = service
                            .localised_page_from_storage(
                                definition,
                                kind,
                                &query(),
                                None,
                                limit,
                                false,
                            )
                            .await
                            .unwrap()
                            .is_some();
                        let touches_title =
                            sort == Some("title") || predicates.iter().any(|p| p.field == "title");
                        let expected = locale != Some("pl") || (kind == "fields" && !touches_title);
                        assert_eq!(by_storage, expected, "{case}");

                        // The total is what the same query returns with no limit or offset.
                        let unpaged = service
                            .query_published_with(
                                kind,
                                PublishedQuery {
                                    limit: 100,
                                    offset: 0,
                                    ..query()
                                },
                                false,
                            )
                            .await
                            .unwrap()
                            .len();
                        for pushdown in [true, false] {
                            let total = service
                                .count_published_with(kind, query(), pushdown)
                                .await
                                .unwrap();
                            assert_eq!(total, unpaged, "{case}: pushdown={pushdown}");
                        }
                    }
                }
            }
        }
    }
}

/// A replacement is a draft change (ADR 0098): the published file stays until publication, and
/// discarding or restoring brings the earlier file back with its facts.
#[tokio::test]
async fn a_replaced_media_file_follows_publication_and_history() {
    let registry =
        Arc::new(Registry::from_yaml(include_str!("../../../contenttypes.yaml")).unwrap());
    let repository = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let root = std::env::temp_dir().join(format!("seder-replace-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let service =
        ContentService::new(registry, repository).with_media_store(MediaStore::new(&root, 64));
    let (old, new): (&[u8], &[u8]) = (b"%PDF-1.7\nold", b"%PDF-1.7\nnewer");
    let id = service.upload_media("prices.pdf", old).await.unwrap().id;
    let bytes = |published| {
        let service = &service;
        let id = id.clone();
        async move {
            service
                .media_original(&id, published)
                .await
                .unwrap()
                .unwrap()
                .bytes
        }
    };
    let audit = service
        .build_audit_event(None, "editor", "update", "media", &id, json!({}))
        .unwrap();

    let refused = service
        .replace_media_file(&id, "prices.txt", b"plain text", None, &audit)
        .await;
    assert!(matches!(refused, Err(ApplicationError::Validation(_))));

    let replaced = service
        .replace_media_file(&id, "prices-2.pdf", new, None, &audit)
        .await
        .unwrap();
    assert_eq!(replaced.data["filename"], "prices-2.pdf");
    assert_eq!(replaced.data["bytes"], new.len());
    assert_eq!(replaced.data["title"], "prices", "the title is kept");
    assert_eq!(
        (bytes(true).await, bytes(false).await),
        (old.to_vec(), new.to_vec())
    );

    assert!(service.discard_changes(&id).await.unwrap());
    assert_eq!(bytes(false).await, old);

    let audit = service
        .build_audit_event(None, "editor", "update", "media", &id, json!({}))
        .unwrap();
    service
        .replace_media_file(&id, "prices-2.pdf", new, None, &audit)
        .await
        .unwrap();
    assert!(service.publish(&id).await.unwrap());
    assert_eq!(bytes(true).await, new);

    let policy = service.resolve_policy("media", &crate::Role::Admin).await;
    let restored = service.restore_revision(&id, 1, &policy).await.unwrap();
    assert_eq!(restored.data["filename"], "prices.pdf");
    assert_eq!(
        (bytes(true).await, bytes(false).await),
        (new.to_vec(), old.to_vec())
    );

    assert!(service
        .trash_record(&id, None, Vec::new(), None)
        .await
        .unwrap());
    assert!(service.purge_record(&id).await.unwrap());
    let left: Vec<_> = std::fs::read_dir(root.join("originals"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "every version is removed: {left:?}");
    std::fs::remove_dir_all(root).unwrap();
}
