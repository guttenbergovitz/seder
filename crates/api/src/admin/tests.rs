use super::*;
use crate::graphql::{MutationRoot, QueryRoot};
use async_graphql::{EmptySubscription, Schema};
use axum::{body::to_bytes, http::Request as HttpRequest};
use std::sync::atomic::{AtomicU64, Ordering};
use storage::{sqlite::SqliteRepository, Repository};
use tower::ServiceExt;

#[tokio::test]
async fn media_uploads_are_checked_and_originals_follow_publication() {
    let root = std::env::temp_dir().join(format!("seder-admin-media-{}", std::process::id()));
    let registry = Arc::new(
            Registry::from_yaml(
                "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      title: {type: text}\n      image: {type: relation, to: media}\n      cover: {type: image}\n      handout: {type: file, accept: [pdf]}\n",
            )
            .unwrap(),
        );
    let repository: Arc<dyn Repository> =
        Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(
        application::ContentService::new(Arc::clone(&registry), repository).with_media_store(
            application::media::MediaStore::new(&root, 1024)
                .with_derivatives(application::media::DEFAULT_PRESETS)
                .unwrap(),
        ),
    );
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let password_hash = {
        use argon2::{
            password_hash::{rand_core::OsRng, PasswordHasher, SaltString},
            Argon2,
        };
        Argon2::default()
            .hash_password(b"pw", &SaltString::generate(&mut OsRng))
            .unwrap()
            .to_string()
    };
    let state = AppState::new(
        Arc::clone(&service),
        registry,
        graphql_schema,
        None,
        Some(AdminCredentials {
            username: "admin".to_string(),
            password_hash,
        }),
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);
    async fn send(router: &Router, request: HttpRequest<Body>) -> (StatusCode, HeaderMap, Vec<u8>) {
        let response = router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, headers, body.to_vec())
    }
    let (_, headers, _) = send(
        &router,
        HttpRequest::builder()
            .method("POST")
            .uri("/admin/login")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("username=admin&password=pw"))
            .unwrap(),
    )
    .await;
    let cookie = headers[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let get = |uri: &str| {
        HttpRequest::builder()
            .uri(uri)
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap()
    };
    let (status, _, page) = send(&router, get("/admin/media")).await;
    assert_eq!(status, StatusCode::OK);
    let page = String::from_utf8(page).unwrap();
    assert!(page.contains("action='/admin/media/upload' enctype='multipart/form-data'"));
    assert!(page.contains("data-nav-group='library'"));
    let csrf = page
        .split_once("name='csrf_token' value='")
        .and_then(|(_, rest)| rest.split_once('\''))
        .unwrap()
        .0
        .to_string();
    let upload = |csrf: &str, name: &str, bytes: &[u8]| {
        let mut body = format!(
                "--b\r\ncontent-disposition: form-data; name=\"csrf_token\"\r\n\r\n{csrf}\r\n--b\r\ncontent-disposition: form-data; name=\"file\"; filename=\"{name}\"\r\ncontent-type: text/plain\r\n\r\n"
            )
            .into_bytes();
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n--b--\r\n");
        HttpRequest::builder()
            .method("POST")
            .uri("/admin/media/upload")
            .header(header::COOKIE, &cookie)
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=b")
            .body(Body::from(body))
            .unwrap()
    };
    let png = {
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            3,
            2,
            image::Rgba([9, 99, 199, 255]),
        ))
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
        bytes
    };
    let png = png.as_slice();

    let (status, _, _) = send(&router, upload("wrong", "a.png", png)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, headers, _) = send(&router, upload(&csrf, "a.exe", b"MZ\x90\x00\x03\x00")).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert!(headers[header::LOCATION]
        .to_str()
        .unwrap()
        .starts_with("/admin/media?upload_error=This%20file%20type%20is%20not%20accepted"));
    let (_, _, page) = send(&router, get(headers[header::LOCATION].to_str().unwrap())).await;
    assert!(String::from_utf8(page)
        .unwrap()
        .contains("This file type is not accepted"));
    let (_, headers, _) = send(&router, upload(&csrf, "big.png", &[0x89; 2048])).await;
    assert!(headers[header::LOCATION]
        .to_str()
        .unwrap()
        .contains("larger"));

    // The client's declared type is ignored; the content decides.
    let (status, headers, _) = send(&router, upload(&csrf, "Łódź map.png", png)).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let id = headers[header::LOCATION]
        .to_str()
        .unwrap()
        .strip_prefix("/admin/records/")
        .and_then(|path| path.strip_suffix("/edit?notice=uploaded"))
        .unwrap()
        .to_string();
    let (_, _, edit) = send(&router, get(&format!("/admin/records/{id}/edit"))).await;
    let edit = String::from_utf8(edit).unwrap();
    assert!(edit.contains("data-focal-picker"));
    assert!(edit.contains(&format!("/media/{id}/original.png")));
    assert!(!edit.contains("name='mime'"));

    let public = |uri: String| HttpRequest::builder().uri(uri).body(Body::empty()).unwrap();
    let (status, headers, body) = send(&router, public(format!("/media/{id}/original.png"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, png);
    assert_eq!(headers[header::CONTENT_TYPE], "image/png");
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert!(headers[header::CONTENT_DISPOSITION]
        .to_str()
        .unwrap()
        .contains("filename*=UTF-8''%C5%81%C3%B3d%C5%BA%20map.png"));
    for missing in [
        format!("/media/{id}/original.jpg"),
        "/media/zz/original.png".to_string(),
    ] {
        assert_eq!(
            send(&router, public(missing)).await.0,
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        send(&router, public(format!("/admin/media/{id}/original")))
            .await
            .0,
        StatusCode::SEE_OTHER
    );

    // Replacing the file (ADR 0098) changes the draft; the public file waits for publication.
    assert!(edit.contains(&format!("action='/admin/media/{id}/replace'")));
    let replacement = {
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            4,
            4,
            image::Rgba([200, 20, 20, 255]),
        ))
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
        bytes
    };
    let replace = |csrf: &str, name: &str, bytes: &[u8]| {
        let (mut parts, body) = upload(csrf, name, bytes).into_parts();
        parts.uri = format!("/admin/media/{id}/replace").parse().unwrap();
        HttpRequest::from_parts(parts, body)
    };
    let (status, _, _) = send(&router, replace("wrong", "b.png", &replacement)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (_, _, page) = send(&router, replace(&csrf, "b.pdf", b"%PDF-1.7\n")).await;
    assert!(String::from_utf8(page)
        .unwrap()
        .contains("of the same type (image/png)"));
    let (status, headers, _) = send(&router, replace(&csrf, "b.png", &replacement)).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(
        headers[header::LOCATION],
        format!("/admin/records/{id}/edit?notice=saved").as_str()
    );
    let original = format!("/media/{id}/original.png");
    assert_eq!(send(&router, public(original.clone())).await.2, png);
    let draft = send(&router, get(&format!("/admin/media/{id}/original"))).await;
    assert_eq!(draft.2, replacement);
    assert!(service.publish(&id).await.unwrap());
    assert_eq!(send(&router, public(original)).await.2, replacement);

    let svg = b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>";
    let (_, headers, _) = send(&router, upload(&csrf, "x.svg", svg)).await;
    let svg_id = headers[header::LOCATION]
        .to_str()
        .unwrap()
        .split('/')
        .nth(3)
        .unwrap()
        .to_string();
    let (_, headers, _) = send(&router, public(format!("/media/{svg_id}/original.svg"))).await;
    assert!(headers[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap()
        .starts_with("sandbox"));

    // Documents download and never render in Seder's origin (ADR 0086).
    let (_, headers, _) = send(&router, upload(&csrf, "table.csv", b"a,b\n1,2\n")).await;
    let csv_id = headers[header::LOCATION]
        .to_str()
        .unwrap()
        .split('/')
        .nth(3)
        .unwrap()
        .to_string();
    let (status, headers, body) =
        send(&router, public(format!("/media/{csv_id}/original.csv"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, b"a,b\n1,2\n");
    assert_eq!(headers[header::CONTENT_TYPE], "text/csv");
    assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert!(headers[header::CONTENT_DISPOSITION]
        .to_str()
        .unwrap()
        .starts_with("attachment; filename=\"table.csv\""));
    assert!(headers[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap()
        .starts_with("sandbox"));

    // Markup is refused as an upload, whatever the extension says.
    let (status, headers, _) = send(&router, upload(&csrf, "page.txt", b"<p>hi</p>")).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert!(headers[header::LOCATION]
        .to_str()
        .unwrap()
        .starts_with("/admin/media?upload_error="));

    // Derivatives (ADR 0052): format from the extension, validators pass through.
    let (status, headers, body) = send(&router, public(format!("/media/{id}/card.webp"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "image/webp");
    assert_eq!(headers[header::CACHE_CONTROL], "public, max-age=3600");
    assert_eq!(image::load_from_memory(&body).unwrap().width(), 800);
    let etag = headers[header::ETAG].clone();
    let conditional = HttpRequest::builder()
        .uri(format!("/media/{id}/card.webp"))
        .header(header::IF_NONE_MATCH, etag)
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&router, conditional).await.0, StatusCode::NOT_MODIFIED);
    for missing in [
        format!("/media/{id}/card.gif"),
        format!("/media/{id}/poster.webp"),
        format!("/media/{svg_id}/card.webp"),
    ] {
        assert_eq!(
            send(&router, public(missing.clone())).await.0,
            StatusCode::NOT_FOUND,
            "{missing}"
        );
    }
    let (_, _, list) = send(&router, get("/admin/media")).await;
    assert!(String::from_utf8(list)
        .unwrap()
        .contains(&format!("/admin/media/{id}/thumb.webp")));

    let (_, headers, _) = send(&router, upload(&csrf, "c.pdf", b"%PDF-1.7\n")).await;
    let pdf_id = headers[header::LOCATION]
        .to_str()
        .unwrap()
        .split('/')
        .nth(3)
        .unwrap()
        .to_string();
    let options = |kind: &str| {
        let router = router.clone();
        let request = get(&format!("/admin/{kind}/options"));
        async move {
            let (status, _, body) = send(&router, request).await;
            assert_eq!(status, StatusCode::OK);
            serde_json::from_slice::<Vec<Value>>(&body).unwrap()
        }
    };
    let images = options("media:image").await;
    assert!(images.iter().all(|option| option["id"] != pdf_id.as_str()));
    assert!(images.iter().any(|option| option["id"] == id.as_str()
        && option["thumbnail"] == format!("/admin/media/{id}/original").as_str()));
    let pdfs = options("media:accept:pdf").await;
    assert!(pdfs.iter().any(|option| option["id"] == pdf_id.as_str()));
    assert!(pdfs.iter().all(|option| option["id"] != id.as_str()));
    let none = options("media:accept:docx").await;
    assert!(none.iter().all(|option| option["id"] != pdf_id.as_str()));
    let files = options("media").await;
    assert!(files
        .iter()
        .any(|option| option["id"] == pdf_id.as_str() && option.get("thumbnail").is_none()));
    let (_, _, new_page) = send(&router, get("/admin/pages/new")).await;
    let new_page = String::from_utf8(new_page).unwrap();
    assert!(new_page.contains("data-reference-type='media:image'"));
    assert!(new_page.contains("data-reference-type='media'"));
    assert!(new_page.contains("data-reference-type='media:accept:pdf'"));

    service.unpublish(&id).await.unwrap();
    assert_eq!(
        send(&router, public(format!("/media/{id}/original.png")))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(&router, public(format!("/media/{id}/card.webp")))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let (status, headers, _) = send(&router, get(&format!("/admin/media/{id}/thumb.webp"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
    let (status, headers, _) = send(&router, get(&format!("/admin/media/{id}/original"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(
        send(&router, get("/admin/media/new")).await.0,
        StatusCode::SEE_OTHER
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn vocabularies_keep_existing_type_and_route_precedence() {
    let registry = Registry::from_yaml(
        r#"
collections:
  articles: {name: Articles, singular_name: Article, fields: {}}
singletons:
  settings: {name: Settings, singular_name: Settings, fields: {}}
taxonomies:
  articles: {name: Article terms, singular_name: Article term, fields: {}}
  settings: {name: Settings terms, singular_name: Settings term, fields: {}}
  dashboard: {name: Dashboard terms, singular_name: Dashboard term, fields: {}}
  assets: {name: Assets, singular_name: Asset, fields: {}}
  topics: {name: Topics, singular_name: Topic, fields: {}}
"#,
    )
    .unwrap();

    let keys: Vec<_> = editable_taxonomies(&registry)
        .map(|(key, _)| key.as_str())
        .collect();
    assert_eq!(keys, ["topics"]);
    assert_eq!(
        editable_type(&registry, "articles").map(|definition| definition.name.as_str()),
        Some("Articles")
    );
    assert_eq!(
        editable_type(&registry, "settings").map(|definition| definition.name.as_str()),
        Some("Settings")
    );
}

#[test]
fn rich_text_editor_is_not_wrapped_in_a_label() {
    // A wrapping label forwards clicks in the editor to the first toolbar button.
    let mut page = String::new();
    let value = serde_json::json!({"type": "doc", "content": [{"type": "paragraph"}]});
    render_editor_field(
        &mut page,
        "body",
        &Field::Richtext {
            required: false,
            localized: false,
            searchable: false,
            admin: None,
            records: Vec::new(),
        },
        Some(&value),
        None,
        &[],
    );
    // Only the image panel's own inputs may have labels; nothing wraps the surface.
    let before_panel = page.split("data-rich-image ").next().unwrap_or_default();
    assert!(!before_panel.contains("<label"));
    assert!(!page
        .split("data-rich-surface")
        .next()
        .unwrap_or_default()
        .contains("<label class='field"));
    assert!(page.contains("aria-labelledby='body-label'"));
    assert!(page.contains("&quot;paragraph&quot;"));
}

#[test]
fn json_tree_escapes_values_and_folds_deep_containers() {
    let tree = ui::json_tree(
        &serde_json::json!({"a<b": "</script>", "list": [1, true, null], "deep": {"x": {}}}),
        1,
    );
    assert!(tree.contains("&quot;a&lt;b&quot;"));
    assert!(tree.contains("&quot;&lt;/script&gt;&quot;"));
    assert!(tree.contains("3 items"));
    assert_eq!(tree.matches("<details class='json-node' open>").count(), 1);
    assert!(tree.contains("{}"));
}

#[test]
fn escape_html_encodes_markup_and_quotes() {
    assert_eq!(
        escape_html("<img src='x'>&"),
        "&lt;img src=&#x27;x&#x27;&gt;&amp;"
    );
}

#[test]
fn timestamps_use_a_readable_utc_date() {
    assert_eq!(display_timestamp("0"), "01 Jan 1970 · 00:00 UTC");
    assert_eq!(display_timestamp("1784793293"), "23 Jul 2026 · 07:54 UTC");
    assert_eq!(display_timestamp("not-a-date"), "not-a-date");
}

#[test]
fn csrf_comparison_rejects_mismatch_and_accepts_equal_values() {
    assert!(csrf_valid("token", "token"));
    assert!(!csrf_valid("token", "other"));
}

#[test]
fn textarea_and_select_forms_round_trip_values_and_escape_option_labels() {
    let registry = Registry::from_yaml(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      summary:\n        type: textarea\n        max_length: 80\n      status:\n        type: select\n        options:\n          draft: Draft\n          live: 'Live & public'\n        default: draft\n",
        )
        .unwrap();
    let form = HashMap::from([
        ("summary".to_string(), "First line\nSecond line".to_string()),
        ("status".to_string(), "live".to_string()),
    ]);
    let (data, errors) = record_data(&registry, "articles", &form);
    assert!(errors.is_empty());
    assert_eq!(data["summary"], "First line\nSecond line");
    assert_eq!(data["status"], "live");

    let page = render_editor(&registry, "articles", Some(&data), None, "csrf", &[], "");
    assert!(page.contains("<textarea id='summary' name='summary' maxlength='80'>"));
    assert!(page.contains("value='live' selected>Live &amp; public"));
}

#[test]
fn publishing_scalar_forms_parse_render_and_preserve_invalid_values() {
    let registry = Registry::from_yaml(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title:\n        type: text\n      slug:\n        type: slug\n        uses: title\n        max_length: 80\n      publication_date:\n        type: date\n      published_at:\n        type: datetime\n      rating:\n        type: number\n        min: 0\n        max: 5\n      sections:\n        type: collection\n        fields:\n          slug:\n            type: slug\n          publication_date:\n            type: date\n          rating:\n            type: number\n",
        )
        .unwrap();
    let form = HashMap::from([
        ("title".to_string(), "Zażółć gęślą jaźń".to_string()),
        ("slug".to_string(), String::new()),
        ("publication_date".to_string(), "2026-12-13".to_string()),
        ("published_at".to_string(), "2026-12-13T10:15".to_string()),
        ("rating".to_string(), "4.5".to_string()),
        ("sections.0.__present".to_string(), "true".to_string()),
        ("sections.0.slug".to_string(), "Déjà vu".to_string()),
        (
            "sections.0.publication_date".to_string(),
            "2026-12-13".to_string(),
        ),
        ("sections.0.rating".to_string(), "2.5".to_string()),
    ]);
    let (data, errors) = record_data(&registry, "articles", &form);
    assert!(errors.is_empty());
    assert_eq!(data["slug"], "");
    assert_eq!(data["published_at"], "2026-12-13T10:15:00Z");
    assert_eq!(data["rating"], 4.5);
    assert_eq!(data["sections"][0]["rating"], 2.5);

    let page = render_editor(&registry, "articles", Some(&data), None, "csrf", &[], "");
    assert!(page.contains("data-slug-source='title'"));
    assert!(page.contains("data-slug-generate hidden><span>Generate from title</span>"));
    assert!(page.contains("maxlength='80'"));
    assert!(page.contains("type='date' id='publication_date' name='publication_date'"));
    assert!(page.contains("type='datetime-local' id='published_at' name='published_at'"));
    assert!(page.contains("value='2026-12-13T10:15:00'"));
    assert!(page.contains(
        "type='number' id='rating' name='rating' value='4.5' step='any' min='0' max='5'"
    ));
    assert!(page.contains("(UTC)"));
    assert!(page.contains(
        "type='date' id='sections.0.publication_date' name='sections.0.publication_date'"
    ));

    let invalid = HashMap::from([
        ("published_at".to_string(), "not-a-date".to_string()),
        ("rating".to_string(), "not-a-number".to_string()),
        ("sections.4.__present".to_string(), "true".to_string()),
        ("sections.4.rating".to_string(), "not-a-score".to_string()),
    ]);
    let (data, errors) = record_data(&registry, "articles", &invalid);
    assert_eq!(errors.len(), 3);
    assert_eq!(data["published_at"], "not-a-date");
    assert_eq!(data["rating"], "not-a-number");
    assert_eq!(data["sections"][0]["rating"], "not-a-score");
    let page = render_editor(
        &registry,
        "articles",
        Some(&data),
        None,
        "csrf",
        &errors,
        "",
    );
    assert!(page.contains("type='text' id='published_at' name='published_at' value='not-a-date'"));
    assert!(page.contains("type='text' id='rating' name='rating' value='not-a-number'"));
    assert!(page.contains("name='sections.0.rating' value='not-a-score' aria-invalid='true' aria-describedby='sections.0.rating-error'"));
}

#[test]
fn zoned_and_partial_dates_round_trip_through_the_editor() {
    let registry = Registry::from_yaml(
        "collections:\n  events:\n    name: Events\n    singular_name: Event\n    fields:\n      season: {type: date, precision: month}\n      year: {type: date, precision: year}\n      starts_at: {type: datetime, timezone: Europe/Warsaw}\n",
    )
    .unwrap();
    let form = |starts_at: &str| {
        HashMap::from([
            ("season".to_string(), "2027-05".to_string()),
            ("year".to_string(), "2027".to_string()),
            ("starts_at".to_string(), starts_at.to_string()),
        ])
    };
    let (data, errors) = record_data(&registry, "events", &form("2027-07-10T18:00"));
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(data["starts_at"], "2027-07-10T16:00:00Z");

    let page = render_editor(&registry, "events", Some(&data), None, "csrf", &[], "");
    assert!(page.contains("type='month' id='season' name='season' value='2027-05'"));
    assert!(page.contains("type='text' id='year' name='year' value='2027' inputmode='numeric'"));
    assert!(page.contains("value='2027-07-10T18:00:00'"));
    assert!(page.contains("(Europe/Warsaw)"));

    // The second 02:30 of the night the clocks go back is shown with its offset, so that
    // saving the form again does not move it an hour.
    let (data, _) = record_data(&registry, "events", &form("2027-10-31T01:30:00Z"));
    let page = render_editor(&registry, "events", Some(&data), None, "csrf", &[], "");
    assert!(
        page.contains("type='text' id='starts_at' name='starts_at' value='2027-10-31T01:30:00Z'")
    );

    let (_, errors) = record_data(&registry, "events", &form("2027-03-28T02:30"));
    assert_eq!(errors.len(), 1, "a skipped local time is refused");
}

#[test]
fn relation_forms_preserve_order_duplicates_and_optional_shapes() {
    let registry = Registry::from_yaml(
        r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      related: {type: relation, to: articles, multiple: true}
      missing: {type: relation, to: articles, multiple: true}
      unknown: {type: relation, to: articles, multiple: true}
      empty: {type: relation, to: articles, multiple: true}
      body:
        type: block
        blocks:
          text:
            fields:
              related: {type: relation, to: articles, multiple: true}
"#,
    )
    .unwrap();
    let form: HashMap<_, _> = [
        ("related.__relations", "array"),
        ("related.8.__present", "true"),
        ("related.8.__record", "beta"),
        ("related.2.__present", "true"),
        ("related.2.__record", "alpha"),
        ("related.9.__present", "true"),
        ("related.9.__record", "alpha"),
        ("related.10.__present", "true"),
        ("related.10.__record", ""),
        ("missing.__relations", "absent"),
        ("unknown.__relations", "null"),
        ("empty.__relations", "array"),
        ("body.1.__present", "true"),
        ("body.1.__type", "text"),
        ("body.1.data.related.__relations", "array"),
        ("body.1.data.related.0.__present", "true"),
        ("body.1.data.related.0.__record", "<invalid ID>"),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value.to_string()))
    .collect();
    let (data, errors) = record_data(&registry, "articles", &form);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        data["related"],
        serde_json::json!(["alpha", "beta", "alpha"])
    );
    assert!(data.get("missing").is_none());
    assert_eq!(data.get("unknown"), Some(&Value::Null));
    assert_eq!(data["empty"], serde_json::json!([]));
    assert_eq!(
        data["body"][0]["data"]["related"],
        serde_json::json!(["<invalid ID>"])
    );
    let page = render_editor(&registry, "articles", Some(&data), None, "csrf", &[], "");
    assert!(page.contains("name='body.0.data.related.0.__record' value='&lt;invalid ID&gt;'"));

    let legacy = HashMap::from([("related".to_string(), r#"["beta","alpha"]"#.to_string())]);
    let (data, errors) = record_data(&registry, "articles", &legacy);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(data["related"], serde_json::json!(["beta", "alpha"]));
}

#[test]
fn multiple_select_forms_preserve_order_and_distinguish_empty_from_omitted() {
    let registry = Registry::from_yaml(
        r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      topics:
        type: select
        multiple: true
        options: {news: News, guide: 'Guide & help'}
        default: [news]
      sections:
        type: collection
        fields:
          topics:
            type: select
            multiple: true
            options: {news: News, guide: Guide}
"#,
    )
    .unwrap();
    let form = HashMap::from([
        ("topics.__choices".to_string(), "true".to_string()),
        ("topics.__choice.10".to_string(), "news".to_string()),
        ("topics.__choice.2".to_string(), "guide".to_string()),
        ("sections.0.__present".to_string(), "true".to_string()),
        (
            "sections.0.topics.__choices".to_string(),
            "true".to_string(),
        ),
    ]);
    let (data, errors) = record_data(&registry, "articles", &form);
    assert!(errors.is_empty());
    assert_eq!(data["topics"], serde_json::json!(["guide", "news"]));
    assert_eq!(data["sections"][0]["topics"], serde_json::json!([]));
    let page = render_editor(&registry, "articles", Some(&data), None, "csrf", &[], "");
    assert!(page.contains("name='topics.__choice.0' value='guide' checked"));
    assert!(page.contains("Guide &amp; help"));
    assert!(page.contains("name='sections.0.topics.__choice.0' value='news'>"));

    let empty = HashMap::from([("topics.__choices".to_string(), "true".to_string())]);
    let (data, _) = record_data(&registry, "articles", &empty);
    assert_eq!(data["topics"], serde_json::json!([]));
    let (data, _) = record_data(&registry, "articles", &HashMap::new());
    assert!(data.get("topics").is_none());
}

#[test]
fn collection_editor_preserves_order_and_exposes_item_controls() {
    let registry = Registry::from_yaml(
            "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      sections:\n        type: collection\n        limit: 3\n        fields:\n          heading:\n            type: text\n            required: true\n          featured:\n            type: boolean\n",
        )
        .unwrap();
    let form = HashMap::from([
        ("sections.1.__present".to_string(), "true".to_string()),
        ("sections.1.heading".to_string(), "Second".to_string()),
        ("sections.0.heading".to_string(), "First".to_string()),
        ("sections.0.__present".to_string(), "true".to_string()),
        (
            "sections.0.featured_present".to_string(),
            "true".to_string(),
        ),
        ("sections.0.featured".to_string(), "on".to_string()),
    ]);
    let (data, errors) = record_data(&registry, "pages", &form);
    assert!(errors.is_empty());
    assert_eq!(data["sections"][0]["heading"], "First");
    assert_eq!(data["sections"][0]["featured"], true);
    assert_eq!(data["sections"][1]["heading"], "Second");

    let page = render_editor(&registry, "pages", Some(&data), None, "csrf", &[], "");
    assert!(page.contains("data-limit='3'"));
    assert!(page.contains("data-collection-action='add'"));
    assert!(page.contains("data-collection-action='remove'"));
    assert!(page.contains("data-collection-action='up'"));
    assert!(page.contains("data-collection-action='down'"));
    assert!(page.contains("sections.0.heading"));
}

#[tokio::test]
async fn administrator_can_create_preview_publish_and_keep_content_after_restart() {
    static NEXT_DB: AtomicU64 = AtomicU64::new(1);
    let database_path = std::env::temp_dir().join(format!(
        "seder-admin-{}-{}.db",
        std::process::id(),
        NEXT_DB.fetch_add(1, Ordering::Relaxed)
    ));
    let database_url = database_path.to_string_lossy().into_owned();
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
      featured:
        type: boolean
        default: true
      views:
        type: integer
        min: 0
      email:
        type: email
      author: {type: relation, to: authors}
      contributors: {type: relation, to: authors, multiple: true}
      sections:
        type: collection
        limit: 3
        fields:
          heading:
            type: text
            required: true
          website:
            type: url
            default: "https://example.com"
          author: {type: relation, to: authors}
          contributors: {type: relation, to: authors, multiple: true}
      body_blocks:
        type: block
        blocks:
          text:
            fields:
              content: {type: textarea, required: true}
          quote:
            fields:
              content: {type: textarea, required: true}
              attribution: {type: text}
              source: {type: relation, to: authors}
              contributors: {type: relation, to: authors, multiple: true}
  authors:
    name: Authors
    singular_name: Author
    fields:
      name: {type: text}
"#,
        )
        .unwrap(),
    );
    let repository = SqliteRepository::connect(&database_url).await.unwrap();
    let repository: Arc<dyn Repository> = Arc::new(repository);
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repository),
    ));
    let author = service
        .create_draft("authors", serde_json::json!({"name": "Ada & <friends>"}))
        .await
        .unwrap();
    let unrelated = service
        .create_draft("articles", serde_json::json!({"title": "Unrelated draft"}))
        .await
        .unwrap();
    assert!(service.public_record(&author.id).await.unwrap().is_none());
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let password_hash = {
        use argon2::{
            password_hash::{rand_core::OsRng, PasswordHasher, SaltString},
            Argon2,
        };
        Argon2::default()
            .hash_password(b"test-admin-password", &SaltString::generate(&mut OsRng))
            .unwrap()
            .to_string()
    };
    let state = AppState::new(
        service,
        Arc::clone(&registry),
        graphql_schema,
        Some("write-token".to_string()),
        Some(AdminCredentials {
            username: "admin".to_string(),
            password_hash,
        }),
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    // Off: no route. On: the page needs a signed-in user, so an anonymous caller is sent to sign
    // in. The catalogue content is checked by `singleton_media_and_catalogue_routes_check_read_rights`.
    let off = auth_router(state.clone(), false)
        .oneshot(
            HttpRequest::builder()
                .uri("/design-system")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(off.status(), StatusCode::NOT_FOUND);
    let on = auth_router(state.clone(), true)
        .oneshot(
            HttpRequest::builder()
                .uri("/design-system")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        on.status().is_redirection(),
        "design-system: {}",
        on.status()
    );
    let router = auth_router(state, false);

    let unauthenticated = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri("/admin/articles/new")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauthenticated.status(), StatusCode::SEE_OTHER);

    let styles = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri("/admin/assets/admin.css")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(styles.status(), StatusCode::OK);
    let styles = to_bytes(styles.into_body(), usize::MAX).await.unwrap();
    let styles = String::from_utf8(styles.to_vec()).unwrap();
    assert!(styles.contains("data-theme='dark'"));

    let login = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/admin/login")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("username=admin&password=test-admin-password"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::SEE_OTHER);
    let cookie = login
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    let dashboard = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri("/admin/dashboard")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dashboard.status(), StatusCode::OK);
    let dashboard = to_bytes(dashboard.into_body(), usize::MAX).await.unwrap();
    let dashboard = String::from_utf8(dashboard.to_vec()).unwrap();
    assert!(dashboard.contains("/admin/assets/admin.css"));
    assert!(dashboard.contains("class='admin-shell'"));

    let new_record = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri("/admin/articles/new")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(new_record.status(), StatusCode::OK);
    assert_eq!(new_record.headers()[header::CACHE_CONTROL], "no-store");
    let page = to_bytes(new_record.into_body(), usize::MAX).await.unwrap();
    let page = String::from_utf8(page.to_vec()).unwrap();
    assert!(page.contains("data-collection-action='add'"));
    assert!(page.contains("name='email' value='' inputmode='email'"));
    assert!(page.contains("value='https://example.com' inputmode='url'"));
    assert!(page.contains("data-block-template='quote'"));
    let author_list = relation_datalist_id("authors");
    assert_eq!(
        page.matches(&format!("<datalist id='{author_list}'>"))
            .count(),
        1
    );
    assert!(page.contains(&format!("name='author' value='' list='{author_list}'")));
    assert!(page.contains(&format!(
        "name='sections.__INDEX__.author' value='' list='{author_list}'"
    )));
    assert!(page.contains(&format!(
        "name='body_blocks.__INDEX__.data.source' value='' list='{author_list}'"
    )));
    assert!(page.contains(&format!(
            "name='body_blocks.__INDEX__.data.contributors.__INDEX__.__record' value='' list='{author_list}'"
        )));
    assert!(page.contains(&format!(
        "<option value='{}'>Ada &amp; &lt;friends&gt;</option>",
        author.id
    )));
    assert!(!page.contains("Unrelated draft"));
    assert!(page.contains("<form method='post' action='/admin/articles' class='editor-grid' id='editor-form' data-editor-form>"));
    let marker = "name='csrf_token' value='";
    let csrf_token = page
        .split_once(marker)
        .and_then(|(_, tail)| tail.split_once('\''))
        .map(|(value, _)| value)
        .unwrap();

    let stale_draft = repository
        .create(&storage::CreateRecord {
            record_type: "articles".to_string(),
            data: serde_json::json!({"title": "Stale draft", "body_blocks": [
                {"type": "quote", "data": {"content": "Preserve draft", "source": "unavailable"}}
            ]}),
            locale: None,
            base_id: None,
            created_by: None,
        })
        .await
        .unwrap();
    let publish_error = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri(format!("/admin/records/{}/publish", stale_draft.id))
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!("csrf_token={csrf_token}")))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(publish_error.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let publish_error = to_bytes(publish_error.into_body(), usize::MAX)
        .await
        .unwrap();
    let publish_error = std::str::from_utf8(&publish_error).unwrap();
    assert!(publish_error.contains("body_blocks[0].data.source"));
    assert!(publish_error.contains("Preserve draft"));
    assert!(repository
        .read_published(&stale_draft.id)
        .await
        .unwrap()
        .is_none());
    drop(repository);

    let invalid_blocks = "body_blocks.3.__present=true&body_blocks.3.__type=text&body_blocks.3.data.content=Opening&body_blocks.6.__present=true&body_blocks.6.__type=quote&body_blocks.6.data.attribution=Ada";
    let invalid_form = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/admin/articles")
                    .header(header::COOKIE, &cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!(
                        "csrf_token={csrf_token}&title=Invalid&featured_present=true&featured=true&views=-1&email=Editor%20%3Ceditor%40example.com%3E&sections.0.__present=true&sections.0.heading=Intro&sections.0.website=ftp%3A%2F%2Fexample.com&{invalid_blocks}"
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
    assert_eq!(invalid_form.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let invalid_page = to_bytes(invalid_form.into_body(), usize::MAX)
        .await
        .unwrap();
    let invalid_page = String::from_utf8(invalid_page.to_vec()).unwrap();
    assert!(invalid_page.contains("name='featured' value='true' checked"));
    assert!(invalid_page.contains("email: expected a valid email address"));
    assert!(invalid_page.contains("sections[0].website: expected an absolute HTTP or HTTPS URL"));
    assert!(invalid_page.contains("name='email' value='Editor &lt;editor@example.com&gt;'"));
    assert!(invalid_page.contains("name='sections.0.website' value='ftp://example.com'"));
    assert!(invalid_page.contains("body_blocks[1].data.content: required field missing"));
    assert!(invalid_page.contains("name='body_blocks.0.data.content'>Opening"));
    assert!(invalid_page.contains("name='body_blocks.1.data.attribution' value='Ada'"));

    let invalid_relation = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/admin/articles")
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "csrf_token={csrf_token}&title=Invalid+relation&author={}",
                    unrelated.id
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(invalid_relation.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let invalid_relation = to_bytes(invalid_relation.into_body(), usize::MAX)
        .await
        .unwrap();
    let invalid_relation = std::str::from_utf8(&invalid_relation).unwrap();
    assert!(invalid_relation.contains("field &#x27;author&#x27; references"));
    assert!(invalid_relation.contains(&format!("name='author' value='{}'", unrelated.id)));
    assert!(invalid_relation.contains("Ada &amp; &lt;friends&gt;"));

    let missing_csrf = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/admin/articles")
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("csrf_token=&title=forged"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_csrf.status(), StatusCode::FORBIDDEN);

    let author_id = &author.id;
    let valid_blocks = format!("{invalid_blocks}&body_blocks.6.data.content=Keep%20going&body_blocks.6.data.source={author_id}&body_blocks.6.data.contributors.__relations=array&body_blocks.6.data.contributors.4.__present=true&body_blocks.6.data.contributors.4.__record={author_id}&body_blocks.9.__present=true&body_blocks.9.__type=text&body_blocks.9.data.content=Closing");
    let references = format!("contributors.__relations=array&contributors.0.__present=true&contributors.0.__record={author_id}&sections.0.contributors.__relations=array&sections.0.contributors.2.__present=true&sections.0.contributors.2.__record={author_id}");
    let create = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/admin/articles")
                    .header(header::COOKIE, &cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!(
                        "csrf_token={csrf_token}&title=%3Cscript%3Ehello%3C%2Fscript%3E&email=Editor%2BNews%40B%C3%BCcher.example&author={author_id}&sections.0.__present=true&sections.0.heading=Intro&sections.0.author={author_id}&sections.0.website=HTTPS%3A%2F%2FB%C3%BCcher.example%2F%C3%9Cber&sections.1.__present=true&sections.1.heading=Details&sections.1.website=&{valid_blocks}&{references}"
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
    assert_eq!(create.status(), StatusCode::SEE_OTHER);
    let location = create
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap();
    let record_id = location
        .strip_prefix("/admin/records/")
        .and_then(|path| path.strip_suffix("/edit?notice=saved"))
        .unwrap();

    let hidden_record_query = serde_json::json!({
        "query": format!("query {{ getDocument(id: \"{record_id}\") {{ id }} }}")
    });
    let hidden_record = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/graphql")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(hidden_record_query.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let hidden_record_body = to_bytes(hidden_record.into_body(), usize::MAX)
        .await
        .unwrap();
    let hidden_record_body = String::from_utf8(hidden_record_body.to_vec()).unwrap();
    assert!(hidden_record_body.contains("\"getDocument\":null"));

    let blocked_mutation = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/graphql")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "query": "mutation { createDocument(type: \"articles\", data: {title: \"unauthorised\"}) { id } }"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
    let blocked_body = to_bytes(blocked_mutation.into_body(), usize::MAX)
        .await
        .unwrap();
    let blocked_body = String::from_utf8(blocked_body.to_vec()).unwrap();
    assert!(blocked_body.contains("Bearer token with content write access required"));

    let preview = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri(format!("/admin/records/{record_id}/preview"))
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(preview.status(), StatusCode::OK);
    let preview_html = to_bytes(preview.into_body(), usize::MAX).await.unwrap();
    let preview_html = String::from_utf8(preview_html.to_vec()).unwrap();
    assert!(preview_html.contains("&lt;script&gt;hello"));
    assert!(preview_html.contains("<p>Opening</p>"));
    assert!(preview_html.contains("<blockquote>Keep going</blockquote>"));
    assert!(preview_html.contains("<p>Closing</p>"));
    assert!(preview_html.find("<p>Opening") < preview_html.find("<blockquote>Keep going"));
    assert!(preview_html.find("<blockquote>Keep going") < preview_html.find("<p>Closing"));

    let public_before_publish = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri(format!("/articles/{record_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(public_before_publish.status(), StatusCode::NOT_FOUND);

    let publish = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri(format!("/admin/records/{record_id}/publish"))
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!("csrf_token={csrf_token}")))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(publish.status(), StatusCode::SEE_OTHER);

    let public = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri(format!("/articles/{record_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(public.status(), StatusCode::OK);
    let html = to_bytes(public.into_body(), usize::MAX).await.unwrap();
    let html = String::from_utf8(html.to_vec()).unwrap();
    assert!(html.contains("&lt;script&gt;hello"));
    assert!(!html.contains("<script>hello"));

    let visible_record_query = serde_json::json!({
        "query": format!("query {{ getDocument(id: \"{record_id}\") {{ id data }} }}")
    });
    let visible_record = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/graphql")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(visible_record_query.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let visible_record_body = to_bytes(visible_record.into_body(), usize::MAX)
        .await
        .unwrap();
    let visible_record_body = String::from_utf8(visible_record_body.to_vec()).unwrap();
    assert!(visible_record_body.contains(record_id));
    assert!(visible_record_body.contains("\"heading\":\"Intro\""));
    assert!(visible_record_body.contains("\"heading\":\"Details\""));
    assert!(visible_record_body.find("Intro") < visible_record_body.find("Details"));

    let edit = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri(format!("/admin/records/{record_id}/edit"))
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let edit_body = to_bytes(edit.into_body(), usize::MAX).await.unwrap();
    let edit_page = String::from_utf8(edit_body.to_vec()).unwrap();
    assert!(edit_page.contains("name='email' value='Editor+News@Bücher.example'"));
    assert!(edit_page.contains("name='sections.0.website' value='HTTPS://Bücher.example/Über'"));
    assert!(edit_page.contains("name='sections.1.website' value='https://example.com'"));
    assert!(edit_page.contains("name='body_blocks.1.__type' value='quote'"));
    assert!(edit_page.contains("name='body_blocks.1.data.attribution' value='Ada'"));
    assert!(edit_page.contains(&format!(
        "name='author' value='{author_id}' list='{author_list}'"
    )));
    assert!(edit_page.contains(&format!(
        "name='sections.0.author' value='{author_id}' list='{author_list}'"
    )));
    assert!(edit_page.contains(&format!(
        "name='body_blocks.1.data.source' value='{author_id}' list='{author_list}'"
    )));
    assert!(edit_page.contains(&format!(
            "name='body_blocks.1.data.contributors.0.__record' value='{author_id}' list='{author_list}'"
        )));
    assert!(edit_page.contains(&format!(
        "name='sections.0.contributors.0.__record' value='{author_id}' list='{author_list}'"
    )));
    assert!(edit_page.contains(&format!(
            "<script type='application/json' data-reference-labels>{{\"{author_id}\":\"Ada & \\u003cfriends>\"}}</script>"
        )));
    assert_eq!(
        edit_page.matches("data-open-dialog='api-preview'").count(),
        1
    );
    assert!(edit_page.contains("Open draft page (new tab)"));
    assert!(edit_page.contains("<span class='json-key'>&quot;getDocument&quot;</span>"));
    assert!(edit_page.contains(&format!("&quot;{author_id}&quot;")));
    for (uri, authenticated, status) in [
        ("/admin/authors/options?q=ADA%20%26", true, StatusCode::OK),
        ("/admin/authors/options?q=nobody", true, StatusCode::OK),
        ("/admin/unknown/options", true, StatusCode::NOT_FOUND),
        ("/admin/authors/options", false, StatusCode::SEE_OTHER),
    ] {
        let mut request = HttpRequest::builder().uri(uri);
        if authenticated {
            request = request.header(header::COOKIE, &cookie);
        }
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), status, "{uri}");
        if status == StatusCode::OK {
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            let options: Value = serde_json::from_slice(&body).unwrap();
            let expected = if uri.contains("ADA") {
                serde_json::json!([{"id": author_id, "label": "Ada & <friends>", "unpublished": true}])
            } else {
                serde_json::json!([])
            };
            assert_eq!(options, expected, "{uri}");
        }
    }
    let edit_csrf = edit_page
        .split_once(marker)
        .and_then(|(_, tail)| tail.split_once('\''))
        .map(|(value, _)| value)
        .unwrap();
    let update = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri(format!("/admin/records/{record_id}/edit"))
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "csrf_token={edit_csrf}&title=New%20draft"
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(update.status(), StatusCode::SEE_OTHER);
    let public_after_edit = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri(format!("/articles/{record_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let public_after_edit_body = to_bytes(public_after_edit.into_body(), usize::MAX)
        .await
        .unwrap();
    let public_after_edit_html = String::from_utf8(public_after_edit_body.to_vec()).unwrap();
    assert!(public_after_edit_html.contains("&lt;script&gt;hello"));
    assert!(public_after_edit_html.contains("<blockquote>Keep going</blockquote>"));
    assert!(!public_after_edit_html.contains("New draft"));

    // Publishing panel and actions (ADR 0043).
    async fn send(router: &Router, request: HttpRequest<Body>) -> (StatusCode, String, String) {
        let response = router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let location = response
            .headers()
            .get(header::LOCATION)
            .map(|value| value.to_str().unwrap().to_string())
            .unwrap_or_default();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, location, String::from_utf8(body.to_vec()).unwrap())
    }
    let get = |uri: String| {
        HttpRequest::builder()
            .uri(uri)
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap()
    };
    let post = |uri: String, body: String| {
        HttpRequest::builder()
            .method("POST")
            .uri(uri)
            .header(header::COOKIE, &cookie)
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap()
    };
    let graphql = |id: &str| {
        let query = serde_json::json!({"query": format!(
            "query {{ getDocument(id: \"{id}\") {{ data firstPublishedAt lastPublishedAt }} }}"
        )});
        HttpRequest::builder()
            .method("POST")
            .uri("/graphql")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(query.to_string()))
            .unwrap()
    };

    let (_, _, changed_page) = send(&router, get(format!("/admin/records/{record_id}/edit"))).await;
    assert!(changed_page.contains("data-status='changed'"));
    assert!(changed_page.contains("<span>Publish changes</span>"));
    assert!(changed_page.contains("data-open-dialog='confirm-discard'"));
    assert!(changed_page.contains("data-open-dialog='confirm-unpublish'"));
    assert!(changed_page.contains("<dt>First published</dt>"));
    let (_, _, published) = send(&router, graphql(record_id)).await;
    let published: Value = serde_json::from_str(&published).unwrap();
    let first = published["data"]["getDocument"]["firstPublishedAt"]
        .as_str()
        .unwrap();
    assert!(first.len() == 20 && first.ends_with('Z'), "{first}");

    let (status, location, _) = send(
        &router,
        post(
            format!("/admin/records/{record_id}/discard"),
            format!("csrf_token={edit_csrf}"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(
        location,
        format!("/admin/records/{record_id}/edit?notice=discarded")
    );
    let (_, _, discarded_page) =
        send(&router, get(format!("/admin/records/{record_id}/edit"))).await;
    assert!(discarded_page.contains("data-status='published'"));
    let editor_form_html = discarded_page
        .split("revision-history")
        .next()
        .unwrap_or(&discarded_page);
    assert!(!editor_form_html.contains("New draft"));
    assert!(discarded_page.contains("ui-diff__old"));

    let (status, location, _) = send(
        &router,
        post(
            "/admin/authors".to_string(),
            format!("csrf_token={edit_csrf}&__intent=publish&name=Grace"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let grace = location
        .strip_prefix("/admin/records/")
        .and_then(|path| path.strip_suffix("/edit?notice=published"))
        .unwrap()
        .to_string();
    let (_, _, visible) = send(&router, graphql(&grace)).await;
    assert!(visible.contains("\"name\":\"Grace\""), "{visible}");

    let (status, _, _) = send(
        &router,
        post(
            format!("/admin/records/{grace}/unpublish"),
            "csrf_token=wrong".to_string(),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, location, _) = send(
        &router,
        post(
            format!("/admin/records/{grace}/unpublish"),
            format!("csrf_token={edit_csrf}"),
        ),
    )
    .await;
    assert_eq!(
        location,
        format!("/admin/records/{grace}/edit?notice=unpublished"),
        "{status}"
    );
    let (_, _, hidden) = send(&router, graphql(&grace)).await;
    assert!(hidden.contains("\"getDocument\":null"), "{hidden}");
    let (_, _, grace_page) = send(&router, get(format!("/admin/records/{grace}/edit"))).await;
    assert!(grace_page.contains("data-status='draft'"));
    assert!(grace_page.contains("<span>Publish now</span>"));
    assert!(grace_page.contains("<dt>First published</dt>"));
    assert!(!grace_page.contains("confirm-unpublish"));

    drop(router);
    drop(registry);
    let reopened: Arc<dyn Repository> =
        Arc::from(storage::create_repository(&database_url).await.unwrap());
    let persisted = reopened.read_published(record_id).await.unwrap().unwrap();
    assert_eq!(persisted.data["title"], "<script>hello</script>");
    assert_eq!(persisted.data["email"], "Editor+News@Bücher.example");
    assert_eq!(
        persisted.data["body_blocks"],
        serde_json::json!([
            {"type": "text", "data": {"content": "Opening"}},
            {"type": "quote", "data": {"content": "Keep going", "attribution": "Ada", "source": author_id, "contributors": [author_id]}},
            {"type": "text", "data": {"content": "Closing"}}
        ])
    );
    assert_eq!(
        persisted.data["contributors"],
        serde_json::json!([author_id])
    );
    assert_eq!(
        persisted.data["sections"][0]["contributors"],
        serde_json::json!([author_id])
    );
    assert_eq!(
        persisted.data["sections"][0]["website"],
        "HTTPS://Bücher.example/Über"
    );
    drop(reopened);
    std::fs::remove_file(database_path).unwrap();
}

#[tokio::test]
async fn inline_drawers_upload_media_and_save_related_records() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  authors:
    name: Authors
    singular_name: Author
    fields:
      name:
        type: text
        required: true
      active:
        type: boolean
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
      author:
        type: relation
        to: authors
      cover:
        type: image
"#,
        )
        .unwrap(),
    );
    let repository: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    let media_dir =
        std::env::temp_dir().join(format!("seder-drawer-test-{}", random_token().unwrap()));
    let service = Arc::new(
        application::ContentService::new(Arc::clone(&registry), repository).with_media_store(
            application::media::MediaStore::new(media_dir.clone(), 1024 * 1024),
        ),
    );
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let password_hash = {
        use argon2::{
            password_hash::{rand_core::OsRng, PasswordHasher, SaltString},
            Argon2,
        };
        Argon2::default()
            .hash_password(b"secret", &SaltString::generate(&mut OsRng))
            .unwrap()
            .to_string()
    };
    let state = AppState::new(
        service,
        registry,
        graphql_schema,
        None,
        Some(AdminCredentials {
            username: "admin".to_string(),
            password_hash,
        }),
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);

    // Sign in and obtain a session cookie + CSRF token.
    let login_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/login")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("username=admin&password=secret"))
                .unwrap(),
        )
        .await
        .unwrap();
    let cookie = login_res
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    // 1. Load related-record drawer with filter prefill.
    let new_drawer = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/authors/drawer/new?filter=%7B%22active%22%3Atrue%7D")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(new_drawer.status(), StatusCode::OK);
    let body = String::from_utf8(
        axum::body::to_bytes(new_drawer.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(body.contains("data-drawer-form"));
    let csrf = body
        .split("name='csrf_token' value='")
        .nth(1)
        .unwrap()
        .split('\'')
        .next()
        .unwrap()
        .to_string();
    assert!(body.contains("name='active' value='true' checked"));

    // 2. Invalid drawer submission returns 422 HTML with inline feedback.
    let invalid = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/authors/drawer")
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!("csrf_token={csrf}&__intent=draft")))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(invalid.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let invalid_body = String::from_utf8(
        axum::body::to_bytes(invalid.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(invalid_body.contains("aria-invalid='true'"));

    // 3. Valid drawer submission creates and publishes the related record as JSON.
    let created = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/admin/authors/drawer")
                    .header(header::COOKIE, &cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!(
                        "csrf_token={csrf}&name=Ada+Lovelace&active_present=true&active=true&__intent=publish"
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let created_json: Value = serde_json::from_slice(
        &axum::body::to_bytes(created.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(created_json["label"], "Ada Lovelace");
    assert_eq!(created_json["status"], "published");
    let author_id = created_json["id"].as_str().unwrap();

    // 4. Quick-edit drawer updates the related record.
    let updated = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/admin/records/{author_id}/drawer"))
                    .header(header::COOKIE, &cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!(
                        "csrf_token={csrf}&name=Augusta+Ada&active_present=true&active=true&__intent=publish"
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
    assert_eq!(updated.status(), StatusCode::OK);
    let updated_json: Value = serde_json::from_slice(
        &axum::body::to_bytes(updated.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(updated_json["label"], "Augusta Ada");

    // 5. Inline media upload JSON mode accepts PNG and rejects PDF when kind=image.
    let boundary = "seder-test-boundary";
    let png = {
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            3,
            2,
            image::Rgba([9, 99, 199, 255]),
        ))
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
        bytes
    };
    let png = png.as_slice();
    let multipart_body = |kind: &str, filename: &str, content_type: &str, bytes: &[u8]| {
        let mut out = Vec::new();
        out.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"csrf_token\"\r\n\r\n{csrf}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"kind\"\r\n\r\n{kind}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n"
                )
                .as_bytes(),
            );
        out.extend_from_slice(bytes);
        out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        out
    };

    let uploaded = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/media/upload")
                .header(header::COOKIE, &cookie)
                .header(header::ACCEPT, "application/json")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(multipart_body(
                    "image",
                    "cover.png",
                    "image/png",
                    png,
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(uploaded.status(), StatusCode::CREATED);
    let media_json: Value = serde_json::from_slice(
        &axum::body::to_bytes(uploaded.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(media_json["mime_type"], "image/png");
    assert!(media_json["id"].as_str().is_some());

    let rejected = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/media/upload")
                .header(header::COOKIE, &cookie)
                .header(header::ACCEPT, "application/json")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(multipart_body(
                    "image",
                    "doc.pdf",
                    "application/pdf",
                    b"%PDF-1.4\n%%EOF",
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rejected.status(), StatusCode::BAD_REQUEST);
    // A refused file leaves no record and no original behind, not even a trashed one.
    let originals = media_dir.join("originals");
    let stored = |dir: &std::path::Path| {
        std::fs::read_dir(dir)
            .map(|entries| entries.count())
            .unwrap_or(0)
    };
    let before_refusal = stored(&originals);
    let refused_again = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/media/upload")
                .header(header::COOKIE, &cookie)
                .header(header::ACCEPT, "application/json")
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(Body::from(multipart_body(
                    "image",
                    "other.pdf",
                    "application/pdf",
                    b"%PDF-1.4\n%%EOF",
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(refused_again.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        stored(&originals),
        before_refusal,
        "a refused PDF must not leave an original on disk"
    );

    let _ = std::fs::remove_dir_all(media_dir);
}

#[tokio::test]
async fn persisted_identities_roles_sessions_and_recovery() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
"#,
        )
        .unwrap(),
    );
    let db_path =
        std::env::temp_dir().join(format!("seder-auth-test-{}.db", random_token().unwrap()));
    let db_url = db_path.to_str().unwrap().to_string();
    let make_router = |repo: Arc<dyn Repository>, creds: Option<AdminCredentials>| {
        let service = Arc::new(application::ContentService::new(
            Arc::clone(&registry),
            repo,
        ));
        let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(Arc::clone(&registry))
            .data(Arc::clone(&service))
            .finish();
        let state = AppState::new(
            service,
            Arc::clone(&registry),
            gql,
            None,
            creds,
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../themes/default/templates/record.html"),
            false,
        );
        auth_router(state, false)
    };

    let repo: Arc<dyn Repository> = Arc::from(storage::create_repository(&db_url).await.unwrap());
    let admin_hash = auth::hash_password("initial-secret".to_string())
        .await
        .unwrap();
    let router = make_router(
        Arc::clone(&repo),
        Some(AdminCredentials {
            username: "admin".to_string(),
            password_hash: admin_hash,
        }),
    );

    let login_as = |app: &Router, user: &str, pass: &str| {
        let app = app.clone();
        let body = format!("username={user}&password={pass}");
        async move {
            let res = app
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/admin/login")
                        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                        .body(Body::from(body))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = res.status();
            let cookie = res
                .headers()
                .get(header::SET_COOKIE)
                .and_then(|v| v.to_str().ok())
                .map(|v| v.split(';').next().unwrap_or("").to_string());
            (status, cookie)
        }
    };

    // 1. Bootstrap initial admin on first login.
    let (status, admin_cookie) = login_as(&router, "admin", "initial-secret").await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let admin_cookie = admin_cookie.unwrap();

    // 2. Session survives router/process restart against the same DB, and a
    // different env ADMIN_USERNAME/ADMIN_PASSWORD does not act as a parallel login.
    drop(router);
    drop(repo);
    let reopened: Arc<dyn Repository> =
        Arc::from(storage::create_repository(&db_url).await.unwrap());
    let parallel_hash = auth::hash_password("parallel-secret".to_string())
        .await
        .unwrap();
    let router = make_router(
        Arc::clone(&reopened),
        Some(AdminCredentials {
            username: "env-admin".to_string(),
            password_hash: parallel_hash,
        }),
    );
    let (parallel_status, _) = login_as(&router, "env-admin", "parallel-secret").await;
    assert_eq!(parallel_status, StatusCode::UNAUTHORIZED);

    let users_page = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/settings/users")
                .header(header::COOKIE, &admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(users_page.status(), StatusCode::OK);
    let users_html = String::from_utf8(
        axum::body::to_bytes(users_page.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    let admin_csrf = users_html
        .split("name='csrf_token' value='")
        .nth(1)
        .unwrap()
        .split('\'')
        .next()
        .unwrap()
        .to_string();

    // 3. Last active admin cannot be disabled or demoted.
    let admin_user = reopened
        .get_user_by_username("admin")
        .await
        .unwrap()
        .unwrap();
    let demote = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/admin/settings/users/{}/update", admin_user.id))
                .header(header::COOKIE, &admin_cookie)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "csrf_token={admin_csrf}&role=editor&active=true"
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(demote.status(), StatusCode::BAD_REQUEST);

    // 4. Admin creates an Editor and a Viewer (CSRF enforced).
    let bad_csrf = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/settings/users/create")
                .header(header::COOKIE, &admin_cookie)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(
                    "csrf_token=wrong&username=ed&password=editor-pass&role=editor",
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_csrf.status(), StatusCode::FORBIDDEN);

    for (uname, pass, role) in [
        ("ed", "editor-pass", "editor"),
        ("vw", "viewer-pass", "viewer"),
    ] {
        let res = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/admin/settings/users/create")
                    .header(header::COOKIE, &admin_cookie)
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!(
                        "csrf_token={admin_csrf}&username={uname}&password={pass}&role={role}"
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::SEE_OTHER);
    }

    // 5. Viewer can read dashboard, cannot create records or access Users/Settings.
    let (vw_status, vw_cookie) = login_as(&router, "vw", "viewer-pass").await;
    assert_eq!(vw_status, StatusCode::SEE_OTHER);
    let vw_cookie = vw_cookie.unwrap();
    let vw_dash = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/dashboard")
                .header(header::COOKIE, &vw_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(vw_dash.status(), StatusCode::OK);
    let vw_dash_html = String::from_utf8(
        axum::body::to_bytes(vw_dash.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    let vw_csrf = vw_dash_html
        .split("name='csrf_token' value='")
        .nth(1)
        .unwrap()
        .split('\'')
        .next()
        .unwrap()
        .to_string();
    let vw_create = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/articles")
                .header(header::COOKIE, &vw_cookie)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!("csrf_token={vw_csrf}&title=Nope")))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(vw_create.status(), StatusCode::FORBIDDEN);
    let vw_users = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/settings/users")
                .header(header::COOKIE, &vw_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(vw_users.status(), StatusCode::FORBIDDEN);

    // 6. Editor can create articles, cannot access Users or Schema Settings.
    let (ed_status, ed_cookie) = login_as(&router, "ed", "editor-pass").await;
    assert_eq!(ed_status, StatusCode::SEE_OTHER);
    let ed_cookie = ed_cookie.unwrap();
    let ed_users = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/settings/users")
                .header(header::COOKIE, &ed_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ed_users.status(), StatusCode::FORBIDDEN);
    let ed_schema = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/settings/schema")
                .header(header::COOKIE, &ed_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ed_schema.status(), StatusCode::FORBIDDEN);

    // 7. Deactivating viewer immediately revokes their session.
    let vw_user = reopened.get_user_by_username("vw").await.unwrap().unwrap();
    let disable_vw = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/admin/settings/users/{}/update", vw_user.id))
                .header(header::COOKIE, &admin_cookie)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!("csrf_token={admin_csrf}&role=viewer")))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(disable_vw.status(), StatusCode::SEE_OTHER);
    let vw_revoked = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/dashboard")
                .header(header::COOKIE, &vw_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(vw_revoked.status(), StatusCode::SEE_OTHER);

    // 8. GraphQL user API tokens enforce ADR 0017 roles.
    let ed_user = reopened.get_user_by_username("ed").await.unwrap().unwrap();
    let (_, ed_token) =
        auth::create_user_api_token(reopened.as_ref(), &ed_user.id, "ed-cli", None, None)
            .await
            .unwrap();
    let gql_create = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/graphql")
                    .header(header::AUTHORIZATION, format!("Bearer {ed_token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"query":"mutation { createDocument(type: \"articles\", data: {title: \"By editor\"}) { id } }"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
    let gql_create_json: Value = serde_json::from_slice(
        &axum::body::to_bytes(gql_create.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    let created_id = gql_create_json["data"]["createDocument"]["id"]
        .as_str()
        .unwrap();
    // Editor cannot delete documents via GraphQL.
    let gql_delete = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/graphql")
                .header(header::AUTHORIZATION, format!("Bearer {ed_token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"query":"mutation {{ deleteDocument(id: \"{created_id}\") }}"}}"#
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    let gql_delete_json: Value = serde_json::from_slice(
        &axum::body::to_bytes(gql_delete.into_body(), usize::MAX)
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(gql_delete_json["errors"].is_array());

    // 9. Logout revokes admin session.
    let logout_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/admin/logout")
                .header(header::COOKIE, &admin_cookie)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!("csrf_token={admin_csrf}")))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(logout_res.status(), StatusCode::SEE_OTHER);
    let after_logout = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/admin/dashboard")
                .header(header::COOKIE, &admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(after_logout.status(), StatusCode::SEE_OTHER);

    // 10. Operator recovery restores login with a new password.
    auth::recover_admin(reopened.as_ref(), "admin", "recovered-pass".to_string())
        .await
        .unwrap();
    let (rec_status, _) = login_as(&router, "admin", "recovered-pass").await;
    assert_eq!(rec_status, StatusCode::SEE_OTHER);

    drop(router);
    drop(reopened);
    let _ = std::fs::remove_file(db_path);
}

#[tokio::test]
async fn public_html_deprecation_headers_and_opt_out_preserve_apis() {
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
    let repo: Arc<dyn Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let record = service
        .create_draft("articles", serde_json::json!({"title": "Headless"}))
        .await
        .unwrap();
    service.publish(&record.id).await.unwrap();
    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let base_state = AppState::new(
        service,
        registry,
        gql,
        None,
        None,
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );

    // Enabled by default: returns 200 with Deprecation + Link headers.
    let enabled_app = auth_router(base_state.clone(), false);
    let res = enabled_app
        .oneshot(
            Request::builder()
                .uri(format!("/articles/{}", record.id))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["deprecation"], "true");
    assert_eq!(
        res.headers()[header::LINK],
        "</api/v1>; rel=\"successor-version\""
    );

    // Disabled via ENABLE_PUBLIC_HTML=0: public HTML returns 404, REST stays 200.
    let disabled_app = auth_router(base_state.with_public_html(false), false);
    let html_res = disabled_app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/articles/{}", record.id))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(html_res.status(), StatusCode::NOT_FOUND);

    let rest_res = disabled_app
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/content/articles/{}", record.id))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rest_res.status(), StatusCode::OK);
}

#[test]
fn login_rate_limiter_blocks_after_threshold_and_clears_user_on_success() {
    let limiter = LoginRateLimiter::new(3, 600);
    assert!(limiter.check_blocked("ip:1.2.3.4", "user:alice").is_none());
    limiter.record_failure("ip:1.2.3.4", "user:alice");
    limiter.record_failure("ip:1.2.3.4", "user:alice");
    assert!(limiter.check_blocked("ip:1.2.3.4", "user:alice").is_none());
    limiter.record_failure("ip:1.2.3.4", "user:alice");

    // Both IP and username buckets are now blocked.
    let retry_after = limiter.check_blocked("ip:1.2.3.4", "user:alice");
    assert!(retry_after.is_some_and(|secs| (1..=600).contains(&secs)));
    // Another IP targeting the same username is still blocked.
    assert!(limiter.check_blocked("ip:5.6.7.8", "user:alice").is_some());

    // Clearing username unblocks a fresh IP while keeping the abusive IP blocked.
    limiter.clear_user("user:alice");
    assert!(limiter.check_blocked("ip:5.6.7.8", "user:alice").is_none());
    assert!(limiter.check_blocked("ip:1.2.3.4", "user:bob").is_some());
}

#[tokio::test]
async fn ready_probe_reports_database_ok() {
    let registry: Registry = serde_saphyr::from_str(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: { type: text, required: true }\n",
        )
        .unwrap();
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::new(registry.clone()),
        repo,
    ));
    let schema = async_graphql::Schema::build(
        crate::graphql::QueryRoot,
        crate::graphql::MutationRoot,
        async_graphql::EmptySubscription,
    )
    .data(Arc::clone(&service))
    .finish();
    let state = AppState::new(
        service,
        Arc::new(registry),
        schema,
        None,
        None,
        PathBuf::from("themes/default/templates/record.html"),
        false,
    );
    let runtime = Arc::new(settings::Runtime::new(state.clone(), None));
    let app = router(state, runtime, false);
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/ready")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let payload: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(payload["status"], "ready");
    assert_eq!(payload["database"], "ok");
}

#[tokio::test]
async fn editorial_review_panel_requests_approves_and_gates_publication() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    workflow: approval
    fields:
      title: {type: text, required: true}
"#,
        )
        .unwrap(),
    );
    let repository: Arc<dyn Repository> =
        Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repository),
    ));
    let draft = service
        .create_draft("articles", serde_json::json!({"title": "Review me"}))
        .await
        .unwrap();
    let password_hash = {
        use argon2::{
            password_hash::{rand_core::OsRng, PasswordHasher, SaltString},
            Argon2,
        };
        Argon2::default()
            .hash_password(b"test-admin-password", &SaltString::generate(&mut OsRng))
            .unwrap()
            .to_string()
    };
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        Arc::clone(&registry),
        graphql_schema,
        Some("write-token".to_string()),
        Some(AdminCredentials {
            username: "admin".to_string(),
            password_hash,
        }),
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);
    let login = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/admin/login")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("username=admin&password=test-admin-password"))
                .unwrap(),
        )
        .await
        .unwrap();
    let cookie = login
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    let edit_uri = format!("/admin/records/{}/edit", draft.id);
    let page = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri(&edit_uri)
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let page = to_bytes(page.into_body(), usize::MAX).await.unwrap();
    let page = std::str::from_utf8(&page).unwrap();
    assert!(page.contains("Review needed"));
    assert!(page.contains("Request review"));
    let marker = "name='csrf_token' value='";
    let csrf_token = page
        .split_once(marker)
        .and_then(|(_, tail)| tail.split_once('\''))
        .map(|(value, _)| value.to_string())
        .unwrap();

    let post = |uri: String, body: String| {
        router.clone().oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri(uri)
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(body))
                .unwrap(),
        )
    };

    let publish_blocked = post(
        format!("/admin/records/{}/publish", draft.id),
        format!("csrf_token={csrf_token}"),
    )
    .await
    .unwrap();
    assert_ne!(publish_blocked.status(), StatusCode::SEE_OTHER);
    assert!(service.public_record(&draft.id).await.unwrap().is_none());

    let requested = post(
        format!("/admin/records/{}/review/request", draft.id),
        format!("csrf_token={csrf_token}"),
    )
    .await
    .unwrap();
    assert_eq!(requested.status(), StatusCode::SEE_OTHER);
    assert!(requested
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .ends_with("notice=review-requested"));

    let page = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri(&edit_uri)
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let page = to_bytes(page.into_body(), usize::MAX).await.unwrap();
    let page = std::str::from_utf8(&page).unwrap();
    assert!(page.contains("In review"));
    assert!(page.contains(&format!("/admin/records/{}/review/approve", draft.id)));

    // The requester cannot approve their own request.
    let self_approval = post(
        format!("/admin/records/{}/review/approve", draft.id),
        format!("csrf_token={csrf_token}&note=Looks+fine"),
    )
    .await
    .unwrap();
    assert!(self_approval
        .headers()
        .get(header::LOCATION)
        .unwrap()
        .to_str()
        .unwrap()
        .ends_with("notice=review-failed"));

    // A second reviewer approves the current revision, then the admin publishes.
    service
        .decide_review(
            &draft.id,
            application::ReviewDecision::Approve,
            "u-reviewer",
            Some("Checked".to_string()),
        )
        .await
        .unwrap();
    let published = post(
        format!("/admin/records/{}/publish", draft.id),
        format!("csrf_token={csrf_token}"),
    )
    .await
    .unwrap();
    assert_eq!(published.status(), StatusCode::SEE_OTHER);
    assert!(service.public_record(&draft.id).await.unwrap().is_some());
}

#[tokio::test]
async fn custom_role_without_grants_is_refused_on_draft_views_and_pickers() {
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
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    let password_hash = auth::hash_password("secret".to_string()).await.unwrap();
    repo.create_user(&storage::User {
        email: None,
        id: "u-reader".to_string(),
        username: "reader".to_string(),
        password_hash: password_hash.clone(),
        role: Role::Custom("reader".to_string()),
        active: true,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let article = service
        .create_draft(
            "articles",
            serde_json::json!({"title": "Unpublished secret"}),
        )
        .await
        .unwrap();
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        service,
        registry,
        graphql_schema,
        None,
        Some(AdminCredentials {
            username: "admin".to_string(),
            password_hash,
        }),
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);

    let login = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/admin/login")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("username=reader&password=secret"))
                .unwrap(),
        )
        .await
        .unwrap();
    let cookie = login
        .headers()
        .get(header::SET_COOKIE)
        .expect("reader signs in")
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    for uri in [
        format!("/admin/records/{}/preview", article.id),
        format!("/admin/records/{}/consumer-preview", article.id),
        format!("/admin/records/{}/edit", article.id),
        format!("/admin/records/{}/drawer/edit", article.id),
        "/admin/articles/options?q=Unpublished".to_string(),
    ] {
        let response = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri(&uri)
                    .header(header::COOKIE, &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{uri}");
    }
}

/// A save that fails validation re-renders the editor. A role that cannot see a hidden field
/// must not get its stored value back in that error view.
#[tokio::test]
async fn duplicate_and_restore_leave_hidden_and_read_only_values_out_of_the_copy() {
    const SECRET: &str = "stored-hidden-note";
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
      internal_notes: {type: text}
"#,
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    let password_hash = auth::hash_password("secret".to_string()).await.unwrap();
    repo.create_user(&storage::User {
        email: None,
        id: "u-limited".to_string(),
        username: "limited".to_string(),
        password_hash: password_hash.clone(),
        role: Role::Custom("limited".to_string()),
        active: true,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    repo.upsert_role(storage::RoleDefinition {
        slug: "limited".to_string(),
        name: "Limited".to_string(),
        description: String::new(),
        is_system: false,
        is_admin: false,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    repo.upsert_role_permission(storage::RolePermission {
        role_slug: "limited".to_string(),
        record_type: "articles".to_string(),
        create_scope: storage::AccessScope::All,
        read_scope: storage::AccessScope::All,
        update_scope: storage::AccessScope::All,
        delete_scope: storage::AccessScope::None,
        publish_scope: storage::AccessScope::None,
        approve_scope: storage::AccessScope::None,
        request_review_scope: storage::AccessScope::None,
        field_rules: std::collections::BTreeMap::from([(
            "internal_notes".to_string(),
            storage::FieldAccess::Hidden,
        )]),
    })
    .await
    .unwrap();
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let article = service
        .create_draft(
            "articles",
            serde_json::json!({"title": "Plan", "internal_notes": SECRET}),
        )
        .await
        .unwrap();
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        registry,
        graphql_schema,
        None,
        Some(AdminCredentials {
            username: "admin".to_string(),
            password_hash,
        }),
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);
    let login = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/admin/login")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("username=limited&password=secret"))
                .unwrap(),
        )
        .await
        .unwrap();
    let cookie = login
        .headers()
        .get(header::SET_COOKIE)
        .expect("limited user signs in")
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let edit = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri(format!("/admin/records/{}/edit", article.id))
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let edit_html = String::from_utf8(
        to_bytes(edit.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    let csrf = edit_html
        .split("name='csrf_token' value='")
        .nth(1)
        .and_then(|rest| rest.split('\'').next())
        .expect("edit form carries a csrf token")
        .to_string();

    let duplicate = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri(format!("/admin/records/{}/duplicate", article.id))
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!("csrf_token={csrf}")))
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(duplicate.status().is_redirection(), "duplicate was refused");
    let copies: Vec<_> = repo
        .list("articles", 10, 0)
        .await
        .unwrap()
        .into_iter()
        .filter(|record| record.id != article.id)
        .collect();
    assert_eq!(copies.len(), 1, "duplicate did not create a record");
    assert_eq!(copies[0].data["title"], "Plan (Copy)");
    assert!(
        copies[0].data.get("internal_notes").is_none(),
        "duplicate carried a hidden value into the copy"
    );

    // Restore of an older revision by the same role keeps the hidden value it cannot write.
    let older = repo
        .get_revision(&article.id, article.revision)
        .await
        .unwrap()
        .unwrap();
    assert!(older.data.get("internal_notes").is_some());
    service
        .update_draft(
            &article.id,
            serde_json::json!({"title": "Newer", "internal_notes": "fresh"}),
        )
        .await
        .unwrap();
    let restored_policy = service
        .resolve_policy("articles", &Role::Custom("limited".to_string()))
        .await;
    service
        .restore_revision(&article.id, article.revision, &restored_policy)
        .await
        .unwrap();
    let draft = repo.read(&article.id).await.unwrap().unwrap();
    assert_eq!(draft.data["title"], "Plan");
    assert_eq!(draft.data["internal_notes"], "fresh");
}

#[tokio::test]
async fn validation_error_view_keeps_hidden_field_values_out_of_reach() {
    const SECRET: &str = "stored-hidden-note";
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, max_length: 8}
      internal_notes: {type: text}
"#,
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    let password_hash = auth::hash_password("secret".to_string()).await.unwrap();
    repo.create_user(&storage::User {
        email: None,
        id: "u-limited".to_string(),
        username: "limited".to_string(),
        password_hash: password_hash.clone(),
        role: Role::Custom("limited".to_string()),
        active: true,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    repo.upsert_role(storage::RoleDefinition {
        slug: "limited".to_string(),
        name: "Limited".to_string(),
        description: String::new(),
        is_system: false,
        is_admin: false,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    repo.upsert_role_permission(storage::RolePermission {
        role_slug: "limited".to_string(),
        record_type: "articles".to_string(),
        create_scope: storage::AccessScope::All,
        read_scope: storage::AccessScope::All,
        update_scope: storage::AccessScope::All,
        delete_scope: storage::AccessScope::None,
        publish_scope: storage::AccessScope::None,
        approve_scope: storage::AccessScope::None,
        request_review_scope: storage::AccessScope::None,
        field_rules: std::collections::BTreeMap::from([(
            "internal_notes".to_string(),
            storage::FieldAccess::Hidden,
        )]),
    })
    .await
    .unwrap();
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let article = service
        .create_draft(
            "articles",
            serde_json::json!({"title": "Short", "internal_notes": SECRET}),
        )
        .await
        .unwrap();
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        service,
        registry,
        graphql_schema,
        None,
        Some(AdminCredentials {
            username: "admin".to_string(),
            password_hash,
        }),
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);
    let login = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/admin/login")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("username=limited&password=secret"))
                .unwrap(),
        )
        .await
        .unwrap();
    let cookie = login
        .headers()
        .get(header::SET_COOKIE)
        .expect("limited user signs in")
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    let edit = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri(format!("/admin/records/{}/edit", article.id))
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let edit_html = String::from_utf8(
        to_bytes(edit.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(!edit_html.contains(SECRET), "edit page leaked hidden value");
    let csrf = edit_html
        .split("name='csrf_token' value='")
        .nth(1)
        .and_then(|rest| rest.split('\'').next())
        .expect("edit form carries a csrf token")
        .to_string();

    // Too long for max_length: the service refuses, and the error view re-renders.
    let save = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri(format!("/admin/records/{}/edit", article.id))
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "csrf_token={csrf}&intent=save&title=This+title+is+far+too+long"
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    let html = String::from_utf8(
        to_bytes(save.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(
        !html.contains(SECRET),
        "error view leaked a hidden value: {html}"
    );
    // The refusal must come from validation and re-render the editor, not from an early exit.
    assert!(
        html.contains("title: max_length 8 exceeded"),
        "expected the validation message in the editor: {html}"
    );
}

/// Form submissions are readable by editors and admins by default, never by viewers.
/// A form can list its own roles, which replaces the default.
#[tokio::test]
async fn form_inbox_follows_the_default_and_the_configured_roles() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
forms:
  contact:
    name: Contact
    fields:
      email: {type: text}
  support:
    name: Support
    inbox_roles: [reviewer]
    fields:
      email: {type: text}
"#,
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    let password_hash = auth::hash_password("secret".to_string()).await.unwrap();
    for (id, username, role) in [
        ("u-editor", "editor", Role::Editor),
        ("u-viewer", "viewer", Role::Viewer),
        (
            "u-reviewer",
            "reviewer",
            Role::Custom("reviewer".to_string()),
        ),
    ] {
        repo.create_user(&storage::User {
            email: None,
            id: id.to_string(),
            username: username.to_string(),
            password_hash: password_hash.clone(),
            role,
            active: true,
            created_at: "1".to_string(),
            updated_at: "1".to_string(),
        })
        .await
        .unwrap();
    }
    repo.upsert_role(storage::RoleDefinition {
        slug: "reviewer".to_string(),
        name: "Reviewer".to_string(),
        description: String::new(),
        is_system: false,
        is_admin: false,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        service,
        registry,
        graphql_schema,
        None,
        Some(AdminCredentials {
            username: "admin".to_string(),
            password_hash,
        }),
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);

    let mut expectations = Vec::new();
    for (username, form, expected) in [
        ("viewer", "contact", StatusCode::FORBIDDEN),
        ("editor", "contact", StatusCode::OK),
        ("reviewer", "contact", StatusCode::FORBIDDEN),
        ("viewer", "support", StatusCode::FORBIDDEN),
        ("editor", "support", StatusCode::FORBIDDEN),
        ("reviewer", "support", StatusCode::OK),
    ] {
        let login = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/admin/login")
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!("username={username}&password=secret")))
                    .unwrap(),
            )
            .await
            .unwrap();
        let cookie = login
            .headers()
            .get(header::SET_COOKIE)
            .expect("user signs in")
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();
        for path in [
            format!("/admin/forms/{form}"),
            format!("/admin/forms/{form}/export.csv"),
        ] {
            let response = router
                .clone()
                .oneshot(
                    HttpRequest::builder()
                        .uri(&path)
                        .header(header::COOKIE, &cookie)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            expectations.push((username, path, response.status(), expected));
        }
    }
    for (username, path, actual, expected) in expectations {
        assert_eq!(actual, expected, "{username} on {path}");
    }
}

/// Every admin record POST route for one record id.
fn admin_record_post_uris(id: &str) -> Vec<String> {
    vec![
        format!("/admin/records/{id}/publish"),
        format!("/admin/records/{id}/unpublish"),
        format!("/admin/records/{id}/review/request"),
        format!("/admin/records/{id}/duplicate"),
        format!("/admin/records/{id}/schedule"),
        format!("/admin/records/{id}/review/approve"),
        format!("/admin/records/{id}/review/reject"),
        format!("/admin/records/{id}/discard"),
        format!("/admin/records/{id}/former-slugs/remove"),
        format!("/admin/records/{id}/revisions/1/restore"),
        format!("/admin/records/{id}/drawer"),
        format!("/admin/records/{id}/edit"),
    ]
}

/// Every admin record POST route is refused for a custom role without grants, with a valid
/// CSRF token, so the refusal comes from the role rather than the CSRF check. An editor
/// holding the same token and record is accepted by the first route, which shows the token
/// itself is good.
#[tokio::test]
async fn custom_role_without_grants_is_refused_on_every_admin_record_post() {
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
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    let password_hash = auth::hash_password("secret".to_string()).await.unwrap();
    for (id, username, role) in [
        ("u-reader", "reader", Role::Custom("reader".to_string())),
        ("u-editor", "editor", Role::Editor),
    ] {
        repo.create_user(&storage::User {
            email: None,
            id: id.to_string(),
            username: username.to_string(),
            password_hash: password_hash.clone(),
            role,
            active: true,
            created_at: "1".to_string(),
            updated_at: "1".to_string(),
        })
        .await
        .unwrap();
    }
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let article = service
        .create_draft(
            "articles",
            serde_json::json!({"title": "Unpublished secret"}),
        )
        .await
        .unwrap();
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        registry,
        graphql_schema,
        None,
        Some(AdminCredentials {
            username: "admin".to_string(),
            password_hash,
        }),
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);

    let (reader_cookie, reader_csrf) = auth::create_browser_session(repo.as_ref(), "u-reader")
        .await
        .unwrap();
    let (editor_cookie, editor_csrf) = auth::create_browser_session(repo.as_ref(), "u-editor")
        .await
        .unwrap();
    let post = |cookie: &str, uri: String, body: String| {
        HttpRequest::builder()
            .method("POST")
            .uri(uri)
            .header(header::COOKIE, format!("seder_session={cookie}"))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap()
    };

    // Control: the editor's token is accepted on a record of its own, so the token is valid
    // and the reader's refusals below come from the role.
    let control_article = service
        .create_draft("articles", serde_json::json!({"title": "Control"}))
        .await
        .unwrap();
    let control = router
        .clone()
        .oneshot(post(
            &editor_cookie,
            format!("/admin/records/{}/publish", control_article.id),
            format!("csrf_token={editor_csrf}"),
        ))
        .await
        .unwrap();
    assert!(
        !control.status().is_client_error(),
        "control editor publish refused: {}",
        control.status()
    );

    let gated = admin_record_post_uris;
    let mut failures = Vec::new();
    for uri in gated(&article.id) {
        let response = router
            .clone()
            .oneshot(post(
                &reader_cookie,
                uri.clone(),
                format!(
                    "csrf_token={reader_csrf}&revision=1&version=0&publish_at=&unpublish_at=&intent=publish&title=Injected"
                ),
            ))
            .await
            .unwrap();
        let status = response.status();
        if status != StatusCode::FORBIDDEN {
            failures.push(format!("{uri} -> {status}"));
        }
    }
    assert!(
        failures.is_empty(),
        "custom role without grants reached admin POST routes:\n{}",
        failures.join("\n")
    );
    let stored = service.preview(&article.id).await.unwrap().unwrap();
    assert_eq!(
        stored.data["title"], "Unpublished secret",
        "the draft changed"
    );
}

/// An own-only role in the admin: its owner can publish their record, another user of the same
/// role is refused on every admin record POST route for it, and the title does not change.
#[tokio::test]
async fn own_only_role_is_refused_on_other_users_records_in_the_admin() {
    use storage::{AccessScope, RoleDefinition, RolePermission};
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
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    let password_hash = auth::hash_password("secret".to_string()).await.unwrap();
    repo.upsert_role(RoleDefinition {
        slug: "copywriter".to_string(),
        name: "Copywriter".to_string(),
        description: "Own drafts only.".to_string(),
        is_system: false,
        is_admin: false,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    repo.upsert_role_permission(RolePermission {
        role_slug: "copywriter".to_string(),
        record_type: "articles".to_string(),
        create_scope: AccessScope::Own,
        read_scope: AccessScope::Own,
        update_scope: AccessScope::Own,
        delete_scope: AccessScope::Own,
        publish_scope: AccessScope::Own,
        approve_scope: AccessScope::None,
        request_review_scope: AccessScope::Own,
        field_rules: Default::default(),
    })
    .await
    .unwrap();
    for (id, username) in [("u-alice", "alice"), ("u-bob", "bob")] {
        repo.create_user(&storage::User {
            email: None,
            id: id.to_string(),
            username: username.to_string(),
            password_hash: password_hash.clone(),
            role: Role::Custom("copywriter".to_string()),
            active: true,
            created_at: "1".to_string(),
            updated_at: "1".to_string(),
        })
        .await
        .unwrap();
    }
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let article = service
        .create_draft_by(
            "articles",
            serde_json::json!({"title": "Alice secret"}),
            Some("u-alice".to_string()),
        )
        .await
        .unwrap();
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        registry,
        graphql_schema,
        None,
        Some(AdminCredentials {
            username: "admin".to_string(),
            password_hash,
        }),
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);
    let (alice_cookie, alice_csrf) = auth::create_browser_session(repo.as_ref(), "u-alice")
        .await
        .unwrap();
    let (bob_cookie, bob_csrf) = auth::create_browser_session(repo.as_ref(), "u-bob")
        .await
        .unwrap();
    let post = |cookie: &str, uri: String, body: String| {
        HttpRequest::builder()
            .method("POST")
            .uri(uri)
            .header(header::COOKIE, format!("seder_session={cookie}"))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap()
    };
    let form = |csrf: &str| {
        format!("csrf_token={csrf}&revision=1&version=0&publish_at=&unpublish_at=&intent=publish&title=Injected")
    };

    // The owner is not blocked by her own role.
    let owner = router
        .clone()
        .oneshot(post(
            &alice_cookie,
            format!("/admin/records/{}/publish", article.id),
            form(&alice_csrf),
        ))
        .await
        .unwrap();
    assert!(
        !owner.status().is_client_error(),
        "owner refused on her own record: {}",
        owner.status()
    );

    let mut failures = Vec::new();
    for uri in admin_record_post_uris(&article.id) {
        let response = router
            .clone()
            .oneshot(post(&bob_cookie, uri.clone(), form(&bob_csrf)))
            .await
            .unwrap();
        let status = response.status();
        if status != StatusCode::FORBIDDEN {
            failures.push(format!("{uri} -> {status}"));
        }
    }
    assert!(
        failures.is_empty(),
        "own-only role reached another user's record in the admin:\n{}",
        failures.join("\n")
    );
    let stored = service.preview(&article.id).await.unwrap().unwrap();
    assert_eq!(stored.data["title"], "Alice secret", "the draft changed");
}

/// Every admin route is declared once, here, with a decision: refused to a role without
/// grants by the matrix above, public by design, or open (handler-checked, no matrix yet).
/// A new route fails this test until it has a line.
#[test]
fn every_admin_route_is_declared_with_a_policy_decision() {
    // Refused to a custom role without grants, or to an own-only role on another user's
    // record, by `custom_role_without_grants_is_refused_on_every_admin_record_post` and
    // `own_only_role_is_refused_on_other_users_records_in_the_admin`, or by the inbox test.
    const MATRIX_COVERED: &[&str] = &[
        "GET /design-system",
        "GET /settings/content/{record_type}",
        "GET /media/{id}/{file}",
        // The root GraphQL endpoint is covered by the policy matrices in crates/api/tests/graphql.rs.
        "GET /graphql",
        "POST /graphql",
        "POST /{record_type}/seo-preview",
        "GET /dashboard",
        "GET /search",
        "GET /{record_type}",
        "POST /{record_type}",
        "GET /{record_type}/new",
        "GET /{record_type}/drawer/new",
        "POST /{record_type}/drawer",
        "POST /{record_type}/bulk",
        "GET /{record_type}/options",
        "GET /{record_type}/navigation",
        "GET /records/{id}/drawer/edit",
        "GET /records/{id}/preview",
        "GET /records/{id}/consumer-preview",
        "POST /records/{record_type}/ai-draft",
        "POST /media/upload",
        "POST /media/{id}/replace",
        "GET /settings/trash",
        "POST /settings/trash/{id}/restore",
        "POST /settings/trash/{id}/purge",
        "POST /settings/users/create",
        "POST /settings/users/{id}/update",
        "POST /settings/users/{id}/password",
        "POST /settings/users/tokens",
        "POST /settings/users/tokens/{id}/revoke",
        "POST /settings/roles/create",
        "GET /settings/roles/{slug}",
        "POST /settings/roles/{slug}/delete",
        "POST /settings/roles/{slug}/permissions/{record_type}",
        "POST /settings/mcp",
        "POST /settings/ai",
        "POST /admin/settings/schema",
        "GET /video-lookup",
        "GET /embed-lookup",
        "GET /location-geocode",
        "POST /records/{id}/publish",
        "POST /records/{id}/review/request",
        "POST /records/{id}/review/approve",
        "POST /records/{id}/review/reject",
        "POST /records/{id}/duplicate",
        "POST /records/{id}/schedule",
        "POST /records/{id}/unpublish",
        "POST /records/{id}/discard",
        "POST /records/{id}/former-slugs/remove",
        "POST /records/{id}/revisions/{revision}/restore",
        "POST /records/{id}/drawer",
        "POST /records/{id}/edit",
        "GET /records/{id}/edit",
        "GET /forms/{form_key}",
        "GET /forms/{form_key}/export.csv",
        "GET /settings/sources",
        "POST /settings/sources/{name}/sync",
        "POST /settings/sources/{name}/dismiss/{id}",
        "GET /settings/webhooks",
        "GET /settings/users",
        "GET /settings/roles",
        "GET /settings/audit",
        "GET /settings/mcp",
        "GET /settings/ai",
        "GET /admin/settings/schema",
        "POST /forms/{form_key}/submissions/{id}/status",
        "POST /forms/{form_key}/submissions/{id}/delete",
    ];
    // Unauthenticated by design (sign-in, password reset, SSO, static assets, probes).
    const PUBLIC: &[&str] = &[
        // Redirects to the dashboard, which is gated. The public record view is open by design.
        "GET /admin",
        "GET /{record_type}/{id}",
        "GET /login",
        "POST /login",
        "GET /login/totp",
        "POST /login/totp",
        "GET /password/forgot",
        "POST /password/forgot",
        "GET /password/reset",
        "POST /password/reset",
        "GET /oidc/login",
        "GET /oidc/callback",
        "GET /assets/{*path}",
        "GET /health",
        "GET /ready",
        "GET /favicon.ico",
        "GET /",
    ];
    // Act on the signed-in user's own account only.
    const ACCOUNT: &[&str] = &[
        "GET /account",
        "POST /account/password",
        "POST /account/totp/setup",
        "POST /account/totp/confirm",
        "POST /account/totp/disable",
        "POST /account/tokens",
        "POST /account/tokens/{id}/revoke",
        "POST /logout",
    ];
    // Checked in the handler (a permission or admin check), but not yet in a role matrix.
    // Each line is a backlog item for the route matrix (seder-8zk).
    const OPEN_BACKLOG: &[&str] = &[];
    let source = include_str!("../admin.rs");
    let mut declared = std::collections::BTreeSet::new();
    for chunk in source.split(".route(").skip(1) {
        let Some(start) = chunk.find('"').map(|i| i + 1) else {
            continue;
        };
        let Some(end) = chunk[start..].find('"').map(|i| start + i) else {
            continue;
        };
        let path = &chunk[start..end];
        for method in ["get", "post", "put", "delete", "patch"] {
            if chunk.contains(&format!("{method}(")) {
                declared.insert(format!("{} {path}", method.to_uppercase()));
            }
        }
    }
    let known: std::collections::BTreeSet<String> = MATRIX_COVERED
        .iter()
        .chain(PUBLIC.iter())
        .chain(ACCOUNT.iter())
        .chain(OPEN_BACKLOG.iter())
        .map(|route| route.to_string())
        .collect();
    let unlisted: Vec<&String> = declared.difference(&known).collect();
    let stale: Vec<&String> = known.difference(&declared).collect();
    assert!(
        unlisted.is_empty(),
        "admin routes with no policy decision: {unlisted:?}"
    );
    assert!(
        stale.is_empty(),
        "declared admin routes that no longer exist: {stale:?}"
    );
}

/// Changing or deleting a submission needs the inbox read rights of its form, and the
/// submission must belong to the form named in the URL.
#[tokio::test]
async fn inbox_actions_follow_inbox_roles_and_stay_on_their_form() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
forms:
  contact:
    name: Contact
    fields:
      email: {type: text}
  support:
    name: Support
    inbox_roles: [reviewer]
    fields:
      email: {type: text}
"#,
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    for (id, username, role) in [
        ("u-admin", "admin-user", Role::Admin),
        ("u-editor", "editor-user", Role::Editor),
        (
            "u-reviewer",
            "reviewer-user",
            Role::Custom("reviewer".to_string()),
        ),
    ] {
        repo.create_user(&storage::User {
            email: None,
            id: id.to_string(),
            username: username.to_string(),
            password_hash: "hash".to_string(),
            role,
            active: true,
            created_at: "1".to_string(),
            updated_at: "1".to_string(),
        })
        .await
        .unwrap();
    }
    repo.upsert_role(storage::RoleDefinition {
        slug: "reviewer".to_string(),
        name: "Reviewer".to_string(),
        description: String::new(),
        is_system: false,
        is_admin: false,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    for (id, form_key) in [("sub-contact", "contact"), ("sub-support", "support")] {
        repo.create_form_submission(
            &storage::FormSubmission {
                id: id.to_string(),
                form_key: form_key.to_string(),
                data: serde_json::json!({"email": "person@example.test"}),
                status: "unread".to_string(),
                submitted_at: "1".to_string(),
                ip_hash: None,
            },
            Vec::new(),
        )
        .await
        .unwrap();
    }
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        service,
        registry,
        graphql_schema,
        None,
        None,
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);

    let status_of = |form: &'static str, id: &'static str| {
        let repo = Arc::clone(&repo);
        async move {
            repo.list_form_submissions(form, None, 10, 0)
                .await
                .unwrap()
                .into_iter()
                .find(|s| s.id == id)
                .map(|s| s.status)
        }
    };
    let post = |cookie: &str, uri: String, body: String| {
        HttpRequest::builder()
            .method("POST")
            .uri(uri)
            .header(header::COOKIE, format!("seder_session={cookie}"))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap()
    };
    let mut sessions = std::collections::HashMap::new();
    for user in ["u-admin", "u-editor", "u-reviewer"] {
        sessions.insert(
            user,
            auth::create_browser_session(repo.as_ref(), user)
                .await
                .unwrap(),
        );
    }
    let (admin_cookie, admin_csrf) = sessions["u-admin"].clone();
    let (editor_cookie, editor_csrf) = sessions["u-editor"].clone();
    let (reviewer_cookie, reviewer_csrf) = sessions["u-reviewer"].clone();

    // Control: the editor reads and changes a submission of the default-access form.
    let response = router
        .clone()
        .oneshot(post(
            &editor_cookie,
            "/admin/forms/contact/submissions/sub-contact/status".into(),
            format!("status=read&csrf_token={editor_csrf}"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        status_of("contact", "sub-contact").await.as_deref(),
        Some("read")
    );

    // The editor cannot read the restricted form, so cannot change or delete there.
    let response = router
        .clone()
        .oneshot(post(
            &editor_cookie,
            "/admin/forms/support/submissions/sub-support/status".into(),
            format!("status=read&csrf_token={editor_csrf}"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = router
        .clone()
        .oneshot(post(
            &editor_cookie,
            "/admin/forms/support/submissions/sub-support/delete".into(),
            format!("csrf_token={editor_csrf}"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        status_of("support", "sub-support").await.as_deref(),
        Some("unread")
    );

    // A role listed in inbox_roles can read the form but has no update right here, so it
    // cannot change the status either.
    let response = router
        .clone()
        .oneshot(post(
            &reviewer_cookie,
            "/admin/forms/support/submissions/sub-support/status".into(),
            format!("status=read&csrf_token={reviewer_csrf}"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        status_of("support", "sub-support").await.as_deref(),
        Some("unread")
    );

    // A submission of another form is not changed through this form's URL, even by a role
    // that may act on this form.
    let response = router
        .clone()
        .oneshot(post(
            &admin_cookie,
            "/admin/forms/contact/submissions/sub-support/status".into(),
            format!("status=read&csrf_token={admin_csrf}"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        status_of("support", "sub-support").await.as_deref(),
        Some("unread")
    );

    // The administrator, who may act on the form, changes and deletes its submission.
    let response = router
        .clone()
        .oneshot(post(
            &admin_cookie,
            "/admin/forms/support/submissions/sub-support/status".into(),
            format!("status=read&csrf_token={admin_csrf}"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        status_of("support", "sub-support").await.as_deref(),
        Some("read")
    );
    let response = router
        .clone()
        .oneshot(post(
            &admin_cookie,
            "/admin/forms/support/submissions/sub-support/delete".into(),
            format!("csrf_token={admin_csrf}"),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(status_of("support", "sub-support").await, None);
}

/// The sidebar lists only the forms whose inbox the role may read, so a name or key of a
/// restricted form does not reach a role outside its inbox.
#[test]
fn sidebar_lists_only_forms_the_role_may_read() {
    let registry = Registry::from_yaml(
        r#"
forms:
  contact:
    name: Contact
    fields:
      email: {type: text}
  support:
    name: Support
    inbox_roles: [reviewer]
    fields:
      email: {type: text}
"#,
    )
    .unwrap();
    let no_collections = std::collections::HashSet::new();
    let page = |role: &Role| {
        super::ui::admin_page(&registry, role, &no_collections, None, "t", "", "csrf")
    };

    let editor = page(&Role::Editor);
    assert!(editor.contains("/admin/forms/contact"));
    assert!(
        !editor.contains("/admin/forms/support"),
        "editor sees a restricted form"
    );

    let viewer = page(&Role::Viewer);
    assert!(
        !viewer.contains("/admin/forms/"),
        "viewer sees a form group"
    );

    let reviewer = page(&Role::Custom("reviewer".to_string()));
    assert!(reviewer.contains("/admin/forms/support"));
    assert!(!reviewer.contains("/admin/forms/contact"));

    let admin = page(&Role::Admin);
    assert!(admin.contains("/admin/forms/contact") && admin.contains("/admin/forms/support"));
}

/// The delivery history shows status and errors to administrators only. Payloads, signatures
/// and target addresses never reach the page, even when a stored error echoes an address.
#[tokio::test]
async fn delivery_history_is_for_administrators_and_hides_payloads_and_urls() {
    let registry = Arc::new(Registry::from_yaml("collections: {}").unwrap());
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    for (id, username, role) in [
        ("u-admin", "admin-user", Role::Admin),
        ("u-editor", "editor-user", Role::Editor),
    ] {
        repo.create_user(&storage::User {
            email: None,
            id: id.to_string(),
            username: username.to_string(),
            password_hash: "hash".to_string(),
            role,
            active: true,
            created_at: "1".to_string(),
            updated_at: "1".to_string(),
        })
        .await
        .unwrap();
    }
    repo.enqueue_webhook_delivery(&storage::WebhookDelivery {
        subject: None,
        id: 0,
        webhook: "deploy".to_string(),
        url: "https://hooks.example/?token=planted-token".to_string(),
        event: "record.published".to_string(),
        body: r#"{"data":{"title":"planted-body"}}"#.to_string(),
        signature: Some("planted-signature".to_string()),
        signature_v2: None,
        signed_at: None,
        status: "failed".to_string(),
        attempts: 3,
        last_error: Some(
            "connect failed for https://hooks.example/?token=planted-token".to_string(),
        ),
        next_attempt_at: 0,
        created_at: 1_800_000_000,
        updated_at: 1_800_000_000,
    })
    .await
    .unwrap();
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        service,
        registry,
        graphql_schema,
        None,
        None,
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);
    let get_page = |cookie: String| {
        let router = router.clone();
        async move {
            router
                .oneshot(
                    HttpRequest::builder()
                        .uri("/admin/settings/webhooks")
                        .header(header::COOKIE, format!("seder_session={cookie}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
        }
    };

    // Control: an editor is refused, so the page is not open to every signed-in role.
    let (editor_cookie, _) = auth::create_browser_session(repo.as_ref(), "u-editor")
        .await
        .unwrap();
    assert_eq!(
        get_page(editor_cookie).await.status(),
        StatusCode::FORBIDDEN
    );

    let (admin_cookie, _) = auth::create_browser_session(repo.as_ref(), "u-admin")
        .await
        .unwrap();
    let response = get_page(admin_cookie).await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let page = String::from_utf8_lossy(&bytes);
    assert!(page.contains("deploy"), "webhook name missing");
    assert!(
        page.contains("connect failed for [url]"),
        "error text missing"
    );
    for planted in [
        "planted-token",
        "planted-body",
        "planted-signature",
        "hooks.example",
    ] {
        assert!(
            !page.contains(planted),
            "{planted} reached the history page"
        );
    }
}

/// Administrative settings pages are for administrators. Roles without user-management rights
/// are refused on each, with an administrator control so the refusal comes from the role. The
/// trash page is not listed: it shows each record only to roles that may read it, by design.
#[tokio::test]
async fn non_administrator_roles_are_refused_on_every_settings_page() {
    let registry = Arc::new(Registry::from_yaml("collections: {}").unwrap());
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    for (id, username, role) in [
        ("u-admin", "admin-user", Role::Admin),
        ("u-editor", "editor-user", Role::Editor),
        ("u-viewer", "viewer-user", Role::Viewer),
        (
            "u-custom",
            "custom-user",
            Role::Custom("outsider".to_string()),
        ),
    ] {
        repo.create_user(&storage::User {
            email: None,
            id: id.to_string(),
            username: username.to_string(),
            password_hash: "hash".to_string(),
            role,
            active: true,
            created_at: "1".to_string(),
            updated_at: "1".to_string(),
        })
        .await
        .unwrap();
    }
    repo.upsert_role(storage::RoleDefinition {
        slug: "outsider".to_string(),
        name: "Outsider".to_string(),
        description: String::new(),
        is_system: false,
        is_admin: false,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        service,
        registry,
        graphql_schema,
        None,
        None,
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);
    let pages = [
        "/admin/settings/users",
        "/admin/settings/roles",
        "/admin/settings/audit",
        "/admin/settings/mcp",
        "/admin/settings/ai",
        "/admin/settings/webhooks",
        "/admin/settings/schema",
    ];
    let status_for = |cookie: String, path: &'static str| {
        let router = router.clone();
        async move {
            router
                .oneshot(
                    HttpRequest::builder()
                        .uri(path)
                        .header(header::COOKIE, format!("seder_session={cookie}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
                .status()
        }
    };

    let (admin_cookie, _) = auth::create_browser_session(repo.as_ref(), "u-admin")
        .await
        .unwrap();
    for path in pages {
        assert_eq!(
            status_for(admin_cookie.clone(), path).await,
            StatusCode::OK,
            "administrator control refused on {path}"
        );
    }
    let mut failures = Vec::new();
    for user in ["u-editor", "u-viewer", "u-custom"] {
        let (cookie, _) = auth::create_browser_session(repo.as_ref(), user)
            .await
            .unwrap();
        for path in pages {
            let status = status_for(cookie.clone(), path).await;
            if status != StatusCode::FORBIDDEN {
                failures.push(format!("{user} on {path} -> {status}"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "non-administrator reached a settings page:\n{}",
        failures.join("\n")
    );
    // Settings changes need the same administrative right as the pages. Each POST carries a
    // complete form, so the refusal comes from the role and not from form parsing.
    let posts: [(&str, &str); 11] = [
        ("/admin/settings/users/u-viewer/update", "role=admin"),
        (
            "/admin/settings/users/u-viewer/password",
            "password=probe-pass-123",
        ),
        ("/admin/settings/users/tokens", "name=probe"),
        ("/admin/settings/users/tokens/missing/revoke", ""),
        ("/admin/settings/roles/outsider/delete", ""),
        (
            "/admin/settings/roles/outsider/permissions/articles",
            "create_scope=all",
        ),
        (
            "/admin/settings/users/create",
            "username=probe-user&password=probe-pass-123&role=viewer",
        ),
        ("/admin/settings/roles/create", "name=Probe&slug=probe"),
        ("/admin/settings/mcp", "mode=read_only"),
        ("/admin/settings/ai", "provider=none"),
        (
            "/admin/settings/schema",
            "version=1&yaml=collections%3A+%7B%7D&intent=save",
        ),
    ];
    // Control: the administrator's role body reaches the handler and is accepted.
    let (admin_cookie, admin_csrf) = auth::create_browser_session(repo.as_ref(), "u-admin")
        .await
        .unwrap();
    let control = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/admin/settings/roles/create")
                .header(header::COOKIE, format!("seder_session={admin_cookie}"))
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!(
                    "csrf_token={admin_csrf}&name=Control&slug=control"
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_ne!(
        control.status(),
        StatusCode::FORBIDDEN,
        "administrator control refused"
    );

    let mut post_failures = Vec::new();
    for user in ["u-editor", "u-viewer", "u-custom"] {
        let (cookie, csrf) = auth::create_browser_session(repo.as_ref(), user)
            .await
            .unwrap();
        for (uri, fields) in posts {
            let response = router
                .clone()
                .oneshot(
                    HttpRequest::builder()
                        .method("POST")
                        .uri(uri)
                        .header(header::COOKIE, format!("seder_session={cookie}"))
                        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                        .body(Body::from(format!("csrf_token={csrf}&{fields}")))
                        .unwrap(),
                )
                .await
                .unwrap();
            if response.status() != StatusCode::FORBIDDEN {
                post_failures.push(format!("{user} POST {uri} -> {}", response.status()));
            }
        }
    }
    assert!(
        post_failures.is_empty(),
        "non-administrator changed a setting:\n{}",
        post_failures.join("\n")
    );
}

/// A role that may read every article but has no right to a hidden field gets no value of
/// that field on any admin editor surface. An administrator control shows the value, so the
/// absence comes from the role.
#[tokio::test]
async fn hidden_field_value_stays_out_of_every_admin_editor_surface() {
    const SECRET: &str = "SECRET-PRIORITY-7731";
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
      priority: {type: text}
"#,
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    repo.upsert_role(storage::RoleDefinition {
        slug: "reader".to_string(),
        name: "Reader".to_string(),
        description: String::new(),
        is_system: false,
        is_admin: false,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    let mut field_rules = std::collections::BTreeMap::new();
    field_rules.insert("priority".to_string(), storage::FieldAccess::Hidden);
    repo.upsert_role_permission(storage::RolePermission {
        role_slug: "reader".to_string(),
        record_type: "articles".to_string(),
        create_scope: storage::AccessScope::None,
        read_scope: storage::AccessScope::All,
        update_scope: storage::AccessScope::All,
        delete_scope: storage::AccessScope::None,
        publish_scope: storage::AccessScope::None,
        approve_scope: storage::AccessScope::None,
        request_review_scope: storage::AccessScope::None,
        field_rules,
    })
    .await
    .unwrap();
    for (id, username, role) in [
        ("u-admin", "admin-user", Role::Admin),
        (
            "u-reader",
            "reader-user",
            Role::Custom("reader".to_string()),
        ),
    ] {
        repo.create_user(&storage::User {
            email: None,
            id: id.to_string(),
            username: username.to_string(),
            password_hash: "hash".to_string(),
            role,
            active: true,
            created_at: "1".to_string(),
            updated_at: "1".to_string(),
        })
        .await
        .unwrap();
    }
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let record = service
        .create_draft_by(
            "articles",
            serde_json::json!({"title": "Visible", "priority": SECRET}),
            Some("u-admin".to_string()),
        )
        .await
        .unwrap();
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        service,
        registry,
        graphql_schema,
        None,
        None,
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);
    let (admin_cookie, _) = auth::create_browser_session(repo.as_ref(), "u-admin")
        .await
        .unwrap();
    let (reader_cookie, _) = auth::create_browser_session(repo.as_ref(), "u-reader")
        .await
        .unwrap();

    let surfaces = [
        format!("/admin/records/{}/edit", record.id),
        format!("/admin/records/{}/drawer/edit", record.id),
        format!("/admin/records/{}/preview", record.id),
        format!("/admin/records/{}/consumer-preview", record.id),
    ];
    // Control: the administrator sees the value on the editor, so the value reaches the page.
    let mut control_seen = false;
    for uri in &surfaces {
        let response = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri(uri)
                    .header(header::COOKIE, format!("seder_session={admin_cookie}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        control_seen |= String::from_utf8_lossy(&bytes).contains(SECRET);
    }
    assert!(
        control_seen,
        "administrator control does not show the value"
    );

    let mut failures = Vec::new();
    for uri in &surfaces {
        let response = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri(uri)
                    .header(header::COOKIE, format!("seder_session={reader_cookie}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let text = String::from_utf8_lossy(&bytes);
        if text.contains(SECRET) {
            failures.push(format!("{uri} shows the hidden value ({status})"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Creating, bulk-changing and drawer-creating records need create or publish rights on the
/// type. A custom role without grants is refused on each, and the administrator control
/// creates a record through the same form, so the refusal comes from the role.
#[tokio::test]
async fn custom_role_without_grants_is_refused_on_admin_record_creation_routes() {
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
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    repo.upsert_role(storage::RoleDefinition {
        slug: "outsider".to_string(),
        name: "Outsider".to_string(),
        description: String::new(),
        is_system: false,
        is_admin: false,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    for (id, username, role) in [
        ("u-admin", "admin-user", Role::Admin),
        (
            "u-outsider",
            "outsider-user",
            Role::Custom("outsider".to_string()),
        ),
    ] {
        repo.create_user(&storage::User {
            email: None,
            id: id.to_string(),
            username: username.to_string(),
            password_hash: "hash".to_string(),
            role,
            active: true,
            created_at: "1".to_string(),
            updated_at: "1".to_string(),
        })
        .await
        .unwrap();
    }
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        registry,
        graphql_schema,
        None,
        None,
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);
    let (admin_cookie, admin_csrf) = auth::create_browser_session(repo.as_ref(), "u-admin")
        .await
        .unwrap();
    let (outsider_cookie, outsider_csrf) =
        auth::create_browser_session(repo.as_ref(), "u-outsider")
            .await
            .unwrap();
    let post = |cookie: &str, uri: &str, body: String| {
        HttpRequest::builder()
            .method("POST")
            .uri(uri)
            .header(header::COOKIE, format!("seder_session={cookie}"))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap()
    };

    // Control: the administrator creates a record through the same create route.
    let response = router
        .clone()
        .oneshot(post(
            &admin_cookie,
            "/admin/articles",
            format!("csrf_token={admin_csrf}&title=Control"),
        ))
        .await
        .unwrap();
    assert!(
        !response.status().is_client_error(),
        "administrator control refused: {}",
        response.status()
    );

    // An administrator's draft: the outsider may not publish it, so it must stay unpublished.
    let bulk_target = service
        .create_draft("articles", serde_json::json!({"title": "Held back"}))
        .await
        .unwrap()
        .id;
    let before = repo.list("articles", 100, 0).await.unwrap().len();
    let routes = [
        (
            "/admin/articles".to_string(),
            format!("csrf_token={outsider_csrf}&title=Injected"),
        ),
        (
            "/admin/articles/drawer".to_string(),
            format!("csrf_token={outsider_csrf}&title=Injected"),
        ),
        (
            "/admin/articles/bulk".to_string(),
            format!("csrf_token={outsider_csrf}&action=publish&ids={bulk_target}"),
        ),
    ];
    let mut failures = Vec::new();
    for (uri, body) in routes {
        let response = router
            .clone()
            .oneshot(post(&outsider_cookie, &uri, body))
            .await
            .unwrap();
        // Create routes refuse the whole request. Bulk answers per record, so it redirects,
        // and the record check below is what shows it changed nothing.
        let expected = if uri.ends_with("/bulk") {
            StatusCode::SEE_OTHER
        } else {
            StatusCode::FORBIDDEN
        };
        if response.status() != expected {
            failures.push(format!("{uri} -> {}", response.status()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let after = repo.list("articles", 100, 0).await.unwrap().len();
    assert_eq!(before, after, "a refused request created a record");
    assert!(
        repo.read_published(&bulk_target).await.unwrap().is_none(),
        "a refused bulk publish published the record"
    );
}

/// The editor's lookup routes need a signed-in user who may read content. Anonymous callers
/// are sent to sign in; a custom role without grants is refused before any provider is called.
/// An editor's request reaches the handler and gets the handler's own answer for an
/// unsupported link, which needs no network.
#[tokio::test]
async fn lookup_routes_need_a_signed_in_reader() {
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
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    repo.upsert_role(storage::RoleDefinition {
        slug: "outsider".to_string(),
        name: "Outsider".to_string(),
        description: String::new(),
        is_system: false,
        is_admin: false,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    for (id, username, role) in [
        ("u-editor", "editor-user", Role::Editor),
        (
            "u-outsider",
            "outsider-user",
            Role::Custom("outsider".to_string()),
        ),
    ] {
        repo.create_user(&storage::User {
            email: None,
            id: id.to_string(),
            username: username.to_string(),
            password_hash: "hash".to_string(),
            role,
            active: true,
            created_at: "1".to_string(),
            updated_at: "1".to_string(),
        })
        .await
        .unwrap();
    }
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        registry,
        graphql_schema,
        None,
        None,
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);
    let (editor_cookie, _) = auth::create_browser_session(repo.as_ref(), "u-editor")
        .await
        .unwrap();
    let (outsider_cookie, _) = auth::create_browser_session(repo.as_ref(), "u-outsider")
        .await
        .unwrap();
    let get = |cookie: Option<&str>, uri: &str| {
        let mut builder = HttpRequest::builder().method("GET").uri(uri);
        if let Some(cookie) = cookie {
            builder = builder.header(header::COOKIE, format!("seder_session={cookie}"));
        }
        builder.body(Body::empty()).unwrap()
    };
    let routes = [
        "/admin/video-lookup?url=https%3A%2F%2Fexample.com%2Fnope",
        "/admin/embed-lookup?url=https%3A%2F%2Fexample.com%2Fnope",
        "/admin/location-geocode",
    ];

    let mut failures = Vec::new();
    for uri in routes {
        let anonymous = router.clone().oneshot(get(None, uri)).await.unwrap();
        if !(anonymous.status().is_redirection() || anonymous.status() == StatusCode::UNAUTHORIZED)
        {
            failures.push(format!("anonymous {uri} -> {}", anonymous.status()));
        }

        let outsider = router
            .clone()
            .oneshot(get(Some(&outsider_cookie), uri))
            .await
            .unwrap();
        if outsider.status() != StatusCode::FORBIDDEN {
            failures.push(format!("outsider {uri} -> {}", outsider.status()));
        }
    }

    // The editor reaches the handler. Geocode without a query is the handler's own 400, and an
    // unsupported link is the lookup's own 422; neither touches a provider.
    let editor = router
        .clone()
        .oneshot(get(
            Some(&editor_cookie),
            "/admin/video-lookup?url=https%3A%2F%2Fexample.com%2Fnope",
        ))
        .await
        .unwrap();
    if editor.status() != StatusCode::UNPROCESSABLE_ENTITY {
        failures.push(format!("editor video-lookup -> {}", editor.status()));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Relation options in an editor are only the records the caller may read. A custom role that
/// may read articles but not authors gets no author options, and an administrator gets both.
/// A role without create rights cannot open the new-record drawer.
#[tokio::test]
async fn relation_options_follow_the_callers_read_rights() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
      author: {type: relation, to: authors}
  authors:
    name: Authors
    singular_name: Author
    fields:
      name: {type: text, required: true}
"#,
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    repo.upsert_role(storage::RoleDefinition {
        slug: "reader".to_string(),
        name: "Reader".to_string(),
        description: String::new(),
        is_system: false,
        is_admin: false,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    repo.upsert_role_permission(storage::RolePermission {
        role_slug: "reader".to_string(),
        record_type: "articles".to_string(),
        create_scope: storage::AccessScope::None,
        read_scope: storage::AccessScope::All,
        update_scope: storage::AccessScope::None,
        delete_scope: storage::AccessScope::None,
        publish_scope: storage::AccessScope::None,
        approve_scope: storage::AccessScope::None,
        request_review_scope: storage::AccessScope::None,
        field_rules: Default::default(),
    })
    .await
    .unwrap();
    for (id, username, role) in [
        ("u-admin", "admin-user", Role::Admin),
        (
            "u-reader",
            "reader-user",
            Role::Custom("reader".to_string()),
        ),
    ] {
        repo.create_user(&storage::User {
            email: None,
            id: id.to_string(),
            username: username.to_string(),
            password_hash: "hash".to_string(),
            role,
            active: true,
            created_at: "1".to_string(),
            updated_at: "1".to_string(),
        })
        .await
        .unwrap();
    }
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let published = service
        .create_draft("authors", serde_json::json!({"name": "Public Author"}))
        .await
        .unwrap();
    service.publish_snapshot(&published).await.unwrap();
    service
        .create_draft("authors", serde_json::json!({"name": "Unreleased Author"}))
        .await
        .unwrap();
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        Arc::clone(&registry),
        graphql_schema,
        None,
        None,
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );

    let reader = editor::relation_datalists(
        &state,
        &Role::Custom("reader".to_string()),
        Some("u-reader"),
        "articles",
    )
    .await
    .unwrap();
    assert!(
        !reader.contains("Public Author") && !reader.contains("Unreleased Author"),
        "a role without read rights on authors saw them: {reader}"
    );

    let admin = editor::relation_datalists(&state, &Role::Admin, Some("u-admin"), "articles")
        .await
        .unwrap();
    assert!(admin.contains("Unreleased Author"), "{admin}");

    let router = auth_router(state, false);
    let (outsider_cookie, _) = {
        repo.upsert_role(storage::RoleDefinition {
            slug: "outsider".to_string(),
            name: "Outsider".to_string(),
            description: String::new(),
            is_system: false,
            is_admin: false,
            created_at: "1".to_string(),
            updated_at: "1".to_string(),
        })
        .await
        .unwrap();
        repo.create_user(&storage::User {
            email: None,
            id: "u-outsider".to_string(),
            username: "outsider-user".to_string(),
            password_hash: "hash".to_string(),
            role: Role::Custom("outsider".to_string()),
            active: true,
            created_at: "1".to_string(),
            updated_at: "1".to_string(),
        })
        .await
        .unwrap();
        auth::create_browser_session(repo.as_ref(), "u-outsider")
            .await
            .unwrap()
    };
    let response = router
        .oneshot(
            HttpRequest::builder()
                .method("GET")
                .uri("/admin/articles/drawer/new")
                .header(header::COOKIE, format!("seder_session={outsider_cookie}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

/// Record, media and trash routes refuse a signed-out caller and a custom role without grants.
/// The dashboard, search and trash pages still open to that role, but hide every record title it
/// may not read. An administrator sees the trashed title, so the hiding is not a broken page.
#[tokio::test]
async fn record_media_and_trash_routes_refuse_a_role_without_grants() {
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
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    repo.upsert_role(storage::RoleDefinition {
        slug: "outsider".to_string(),
        name: "Outsider".to_string(),
        description: String::new(),
        is_system: false,
        is_admin: false,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    for (id, username, role) in [
        ("u-admin", "admin-user", Role::Admin),
        (
            "u-outsider",
            "outsider-user",
            Role::Custom("outsider".to_string()),
        ),
    ] {
        repo.create_user(&storage::User {
            email: None,
            id: id.to_string(),
            username: username.to_string(),
            password_hash: "hash".to_string(),
            role,
            active: true,
            created_at: "1".to_string(),
            updated_at: "1".to_string(),
        })
        .await
        .unwrap();
    }
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let live = service
        .create_draft(
            "articles",
            serde_json::json!({"title": "Hidden Live Title"}),
        )
        .await
        .unwrap();
    let gone = service
        .create_draft(
            "articles",
            serde_json::json!({"title": "Hidden Trashed Title"}),
        )
        .await
        .unwrap();
    service.delete_draft(&gone.id).await.unwrap();
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        registry,
        graphql_schema,
        None,
        None,
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);
    let (outsider_cookie, outsider_csrf) =
        auth::create_browser_session(repo.as_ref(), "u-outsider")
            .await
            .unwrap();
    let (admin_cookie, _) = auth::create_browser_session(repo.as_ref(), "u-admin")
        .await
        .unwrap();

    let send = |cookie: Option<&str>, method: &str, uri: &str, content_type: &str, body: String| {
        let mut builder = HttpRequest::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, content_type);
        if let Some(cookie) = cookie {
            builder = builder.header(header::COOKIE, format!("seder_session={cookie}"));
        }
        builder.body(Body::from(body)).unwrap()
    };
    let form = "application/x-www-form-urlencoded";
    let live_id = live.id.clone();
    let gone_id = gone.id.clone();
    let multipart = format!(
        "--seder-probe\r\nContent-Disposition: form-data; name=\"csrf_token\"\r\n\r\n{outsider_csrf}\r\n--seder-probe--\r\n"
    );
    let refused: Vec<(&str, String, &str, String)> = vec![
        ("GET", "/admin/articles".into(), form, String::new()),
        ("GET", "/admin/articles/new".into(), form, String::new()),
        ("GET", "/admin/articles/options".into(), form, String::new()),
        (
            "GET",
            "/admin/articles/navigation".into(),
            form,
            String::new(),
        ),
        (
            "GET",
            format!("/admin/records/{live_id}/drawer/edit"),
            form,
            String::new(),
        ),
        (
            "GET",
            format!("/admin/records/{live_id}/preview"),
            form,
            String::new(),
        ),
        (
            "GET",
            format!("/admin/records/{live_id}/consumer-preview"),
            form,
            String::new(),
        ),
        (
            "POST",
            "/admin/articles/drawer".into(),
            form,
            format!("csrf_token={outsider_csrf}&title=X"),
        ),
        (
            "POST",
            "/admin/records/articles/ai-draft".into(),
            "application/json",
            format!("{{\"csrf_token\":\"{outsider_csrf}\",\"prompt\":\"x\"}}"),
        ),
        (
            "POST",
            format!("/admin/settings/trash/{gone_id}/restore"),
            form,
            format!("csrf_token={outsider_csrf}"),
        ),
        (
            "POST",
            format!("/admin/settings/trash/{gone_id}/purge"),
            form,
            format!("csrf_token={outsider_csrf}"),
        ),
        (
            "POST",
            "/admin/media/upload".into(),
            "multipart/form-data; boundary=seder-probe",
            multipart.clone(),
        ),
        (
            "POST",
            format!("/admin/media/{live_id}/replace"),
            "multipart/form-data; boundary=seder-probe",
            multipart,
        ),
    ];

    let mut failures = Vec::new();
    for (method, uri, content_type, body) in &refused {
        let anonymous = router
            .clone()
            .oneshot(send(None, method, uri, content_type, body.clone()))
            .await
            .unwrap();
        if !(anonymous.status().is_redirection() || anonymous.status() == StatusCode::UNAUTHORIZED)
        {
            failures.push(format!(
                "anonymous {method} {uri} -> {}",
                anonymous.status()
            ));
        }
        let outsider = router
            .clone()
            .oneshot(send(
                Some(&outsider_cookie),
                method,
                uri,
                content_type,
                body.clone(),
            ))
            .await
            .unwrap();
        if outsider.status() != StatusCode::FORBIDDEN {
            failures.push(format!("outsider {method} {uri} -> {}", outsider.status()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));

    // The trashed record is still in the database for the restore and purge checks above.
    assert!(
        service.read_trashed(&gone_id).await.unwrap().is_some(),
        "a refused request changed the trashed record"
    );

    for uri in [
        "/admin/dashboard",
        "/admin/search?q=hidden",
        "/admin/settings/trash",
    ] {
        let response = router
            .clone()
            .oneshot(send(
                Some(&outsider_cookie),
                "GET",
                uri,
                form,
                String::new(),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
        let html = String::from_utf8(
            to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        assert!(
            !html.contains("Hidden Live Title") && !html.contains("Hidden Trashed Title"),
            "{uri} showed a title the role may not read"
        );
    }

    // Control: the administrator sees the trashed title on the trash page.
    let response = router
        .clone()
        .oneshot(send(
            Some(&admin_cookie),
            "GET",
            "/admin/settings/trash",
            form,
            String::new(),
        ))
        .await
        .unwrap();
    let html = String::from_utf8(
        to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(
        html.contains("Hidden Trashed Title"),
        "administrator control missing the trashed title"
    );
}

/// The SEO preview reads a record's first publication date when given its id, so it needs the
/// caller's read rights on that record. Without an id it only works on the submitted fields.
#[tokio::test]
async fn seo_preview_needs_read_rights_on_the_record_it_names() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    seo: true
    fields:
      title: {type: text, required: true}
"#,
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    repo.upsert_role(storage::RoleDefinition {
        slug: "outsider".to_string(),
        name: "Outsider".to_string(),
        description: String::new(),
        is_system: false,
        is_admin: false,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    for (id, username, role) in [
        ("u-editor", "editor-user", Role::Editor),
        (
            "u-outsider",
            "outsider-user",
            Role::Custom("outsider".to_string()),
        ),
    ] {
        repo.create_user(&storage::User {
            email: None,
            id: id.to_string(),
            username: username.to_string(),
            password_hash: "hash".to_string(),
            role,
            active: true,
            created_at: "1".to_string(),
            updated_at: "1".to_string(),
        })
        .await
        .unwrap();
    }
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let draft = service
        .create_draft("articles", serde_json::json!({"title": "Probe"}))
        .await
        .unwrap();
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        registry,
        graphql_schema,
        None,
        None,
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);
    let (outsider_cookie, outsider_csrf) =
        auth::create_browser_session(repo.as_ref(), "u-outsider")
            .await
            .unwrap();
    let (editor_cookie, editor_csrf) = auth::create_browser_session(repo.as_ref(), "u-editor")
        .await
        .unwrap();
    let post = |cookie: &str, body: String| {
        HttpRequest::builder()
            .method("POST")
            .uri("/admin/articles/seo-preview")
            .header(header::COOKIE, format!("seder_session={cookie}"))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(body))
            .unwrap()
    };
    let id = &draft.id;

    let outsider = router
        .clone()
        .oneshot(post(
            &outsider_cookie,
            format!("csrf_token={outsider_csrf}&title=X&__seo_record_id={id}"),
        ))
        .await
        .unwrap();
    assert_eq!(outsider.status(), StatusCode::FORBIDDEN);

    let without_id = router
        .clone()
        .oneshot(post(
            &outsider_cookie,
            format!("csrf_token={outsider_csrf}&title=X"),
        ))
        .await
        .unwrap();
    assert_eq!(without_id.status(), StatusCode::OK);

    let editor = router
        .clone()
        .oneshot(post(
            &editor_cookie,
            format!("csrf_token={editor_csrf}&title=X&__seo_record_id={id}"),
        ))
        .await
        .unwrap();
    assert_eq!(editor.status(), StatusCode::OK, "editor control refused");
}

/// The singleton editor, the design-system page and the admin media file need the same care as
/// the record routes: a role without read rights is refused, and sign-in is required.
#[tokio::test]
async fn singleton_media_and_catalogue_routes_check_read_rights() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
singletons:
  site:
    name: Site
    singular_name: Site
    fields:
      motto: {type: text}
"#,
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    repo.upsert_role(storage::RoleDefinition {
        slug: "outsider".to_string(),
        name: "Outsider".to_string(),
        description: String::new(),
        is_system: false,
        is_admin: false,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    for (id, username, role) in [
        ("u-admin", "admin-user", Role::Admin),
        (
            "u-outsider",
            "outsider-user",
            Role::Custom("outsider".to_string()),
        ),
    ] {
        repo.create_user(&storage::User {
            email: None,
            id: id.to_string(),
            username: username.to_string(),
            password_hash: "hash".to_string(),
            role,
            active: true,
            created_at: "1".to_string(),
            updated_at: "1".to_string(),
        })
        .await
        .unwrap();
    }
    let root = std::env::temp_dir().join(format!("seder-singleton-media-{}", std::process::id()));
    let service = Arc::new(
        application::ContentService::new(Arc::clone(&registry), Arc::clone(&repo))
            .with_media_store(
                application::media::MediaStore::new(&root, 1024)
                    .with_derivatives(application::media::DEFAULT_PRESETS)
                    .unwrap(),
            ),
    );
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x03\0\0\0\x02\x08\x06\0\0\0";
    let media = service.upload_media("probe.png", png).await.unwrap();
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        registry,
        graphql_schema,
        None,
        None,
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, true);
    let (outsider_cookie, _) = auth::create_browser_session(repo.as_ref(), "u-outsider")
        .await
        .unwrap();
    let (admin_cookie, _) = auth::create_browser_session(repo.as_ref(), "u-admin")
        .await
        .unwrap();
    let get = |cookie: Option<&str>, uri: &str| {
        let mut builder = HttpRequest::builder().method("GET").uri(uri);
        if let Some(cookie) = cookie {
            builder = builder.header(header::COOKIE, format!("seder_session={cookie}"));
        }
        builder.body(Body::empty()).unwrap()
    };

    let anonymous = router
        .clone()
        .oneshot(get(None, "/design-system"))
        .await
        .unwrap();
    assert!(
        anonymous.status().is_redirection() || anonymous.status() == StatusCode::UNAUTHORIZED,
        "design-system open to anonymous callers: {}",
        anonymous.status()
    );
    let admin = router
        .clone()
        .oneshot(get(Some(&admin_cookie), "/design-system"))
        .await
        .unwrap();
    assert_eq!(admin.status(), StatusCode::OK);
    let page = String::from_utf8(
        to_bytes(admin.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(page.contains("Component catalogue"));
    assert!(page.contains("Copy HTML"));
    assert!(!page.contains("<form"));

    let outsider = router
        .clone()
        .oneshot(get(Some(&outsider_cookie), "/admin/settings/content/site"))
        .await
        .unwrap();
    assert_eq!(outsider.status(), StatusCode::FORBIDDEN, "singleton editor");
    let admin = router
        .clone()
        .oneshot(get(Some(&admin_cookie), "/admin/settings/content/site"))
        .await
        .unwrap();
    assert_eq!(admin.status(), StatusCode::OK, "administrator control");

    let outsider = router
        .clone()
        .oneshot(get(
            Some(&outsider_cookie),
            &format!("/admin/media/{}/original.png", media.id),
        ))
        .await
        .unwrap();
    assert_eq!(outsider.status(), StatusCode::FORBIDDEN, "media file");
}

/// A role without create rights cannot upload media, whatever the form carries: the role is
/// checked before the multipart body is read, so the request has no CSRF token here.
#[tokio::test]
async fn custom_role_without_grants_cannot_upload_media() {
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
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    let password_hash = auth::hash_password("secret".to_string()).await.unwrap();
    repo.create_user(&storage::User {
        email: None,
        id: "u-reader".to_string(),
        username: "reader".to_string(),
        password_hash: password_hash.clone(),
        role: Role::Custom("reader".to_string()),
        active: true,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        service,
        registry,
        graphql_schema,
        None,
        Some(AdminCredentials {
            username: "admin".to_string(),
            password_hash,
        }),
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);

    let login = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/admin/login")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("username=reader&password=secret"))
                .unwrap(),
        )
        .await
        .unwrap();
    let cookie = login
        .headers()
        .get(header::SET_COOKIE)
        .expect("reader signs in")
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    let body = "--b\r\ncontent-disposition: form-data; name=\"kind\"\r\n\r\nimage\r\n\
        --b\r\ncontent-disposition: form-data; name=\"file\"; filename=\"a.png\"\r\n\
        content-type: image/png\r\n\r\nnot really a png\r\n--b--\r\n";
    let response = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/admin/media/upload")
                .header(header::COOKIE, &cookie)
                .header(header::CONTENT_TYPE, "multipart/form-data; boundary=b")
                .header(header::ACCEPT, "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let reply = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    // The role's message, not a CSRF refusal: only the permission check says this.
    assert!(
        String::from_utf8_lossy(&reply).contains("Insufficient permissions to upload media."),
        "{}",
        String::from_utf8_lossy(&reply)
    );
}

/// Command search lists only the types the role may read: a role without read rights on a
/// collection gets neither its name nor its "New" entry.
#[tokio::test]
async fn command_search_hides_types_the_role_cannot_read() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
  press:
    name: Press releases
    singular_name: Press release
    fields:
      title: {type: text}
"#,
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    let password_hash = auth::hash_password("secret".to_string()).await.unwrap();
    repo.create_user(&storage::User {
        email: None,
        id: "u-reader".to_string(),
        username: "reader".to_string(),
        password_hash: password_hash.clone(),
        role: Role::Custom("reader".to_string()),
        active: true,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    // The role may read and create articles only.
    repo.upsert_role(storage::RoleDefinition {
        slug: "reader".to_string(),
        name: "Reader".to_string(),
        description: String::new(),
        is_system: false,
        is_admin: false,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    repo.upsert_role_permission(storage::RolePermission {
        role_slug: "reader".to_string(),
        record_type: "articles".to_string(),
        create_scope: storage::AccessScope::All,
        read_scope: storage::AccessScope::All,
        update_scope: storage::AccessScope::None,
        delete_scope: storage::AccessScope::None,
        publish_scope: storage::AccessScope::None,
        approve_scope: storage::AccessScope::None,
        request_review_scope: storage::AccessScope::None,
        field_rules: std::collections::BTreeMap::new(),
    })
    .await
    .unwrap();
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        service,
        registry,
        graphql_schema,
        None,
        Some(AdminCredentials {
            username: "admin".to_string(),
            password_hash,
        }),
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);
    let login = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/admin/login")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("username=reader&password=secret"))
                .unwrap(),
        )
        .await
        .unwrap();
    let cookie = login
        .headers()
        .get(header::SET_COOKIE)
        .expect("reader signs in")
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let response = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri("/admin/search?q=press")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let reply = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let reply = String::from_utf8_lossy(&reply);
    assert!(
        !reply.contains("Press releases") && !reply.contains("New Press release"),
        "unreadable type offered in command search: {reply}"
    );
    let response = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri("/admin/search?q=article")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let reply = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert!(
        String::from_utf8_lossy(&reply).contains("Articles"),
        "a readable type must still be offered"
    );
}

/// The sidebar names only the collections the role may read.
#[test]
fn sidebar_lists_only_collections_the_role_may_read() {
    let registry = Registry::from_yaml(
        r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
  press:
    name: Press releases
    singular_name: Press release
    fields:
      title: {type: text}
"#,
    )
    .unwrap();
    let readable: std::collections::HashSet<String> =
        std::iter::once("articles".to_string()).collect();
    let page = super::ui::admin_page(&registry, &Role::Editor, &readable, None, "t", "", "csrf");
    assert!(
        page.contains("/admin/articles"),
        "a readable type is missing"
    );
    assert!(
        !page.contains("Press releases") && !page.contains("/admin/press"),
        "an unreadable type is named in the sidebar"
    );
}

/// The used-in list on a media item names only the records the viewer may read. A role that
/// reads media but not the referencing type does not see the article, while the administrator
/// does.
#[tokio::test]
async fn used_in_hides_referencing_records_the_role_cannot_read() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
      hero: {type: image}
"#,
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    let password_hash = auth::hash_password("secret".to_string()).await.unwrap();
    repo.create_user(&storage::User {
        email: None,
        id: "u-owner".to_string(),
        username: "owner".to_string(),
        password_hash: password_hash.clone(),
        role: Role::Admin,
        active: true,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    repo.create_user(&storage::User {
        email: None,
        id: "u-reader".to_string(),
        username: "reader".to_string(),
        password_hash: password_hash.clone(),
        role: Role::Custom("reader".to_string()),
        active: true,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    repo.upsert_role(storage::RoleDefinition {
        slug: "reader".to_string(),
        name: "Reader".to_string(),
        description: String::new(),
        is_system: false,
        is_admin: false,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    // Reads media, nothing else.
    repo.upsert_role_permission(storage::RolePermission {
        role_slug: "reader".to_string(),
        record_type: schema::MEDIA_TYPE.to_string(),
        create_scope: storage::AccessScope::None,
        read_scope: storage::AccessScope::All,
        update_scope: storage::AccessScope::None,
        delete_scope: storage::AccessScope::None,
        publish_scope: storage::AccessScope::None,
        approve_scope: storage::AccessScope::None,
        request_review_scope: storage::AccessScope::None,
        field_rules: std::collections::BTreeMap::new(),
    })
    .await
    .unwrap();
    let root = std::env::temp_dir().join(format!("seder-used-in-{}", std::process::id()));
    let service = Arc::new(
        application::ContentService::new(Arc::clone(&registry), Arc::clone(&repo))
            .with_media_store(
                application::media::MediaStore::new(&root, 1024)
                    .with_derivatives(application::media::DEFAULT_PRESETS)
                    .unwrap(),
            ),
    );
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x03\0\0\0\x02\x08\x06\0\0\0";
    let media = service.upload_media("logo.png", png).await.unwrap();
    service
        .create_draft(
            "articles",
            serde_json::json!({"title": "Used Hero Title", "hero": media.id}),
        )
        .await
        .unwrap();
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        service,
        registry,
        graphql_schema,
        None,
        Some(AdminCredentials {
            username: "admin".to_string(),
            password_hash,
        }),
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);

    async fn signed_in_page(router: &axum::Router, user: &str, uri: &str) -> (StatusCode, String) {
        let login = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/admin/login")
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .body(Body::from(format!("username={user}&password=secret")))
                    .unwrap(),
            )
            .await
            .unwrap();
        let login_status = login.status();
        let cookie = login
            .headers()
            .get(header::SET_COOKIE)
            .unwrap_or_else(|| panic!("{user} sign-in returned {login_status}"))
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_string();
        let response = router
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri(uri)
                    .header(header::COOKIE, cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    let uri = format!("/admin/records/{}/edit", media.id);
    let (status, page) = signed_in_page(&router, "owner", &uri).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        page.contains("Used Hero Title"),
        "control: the administrator must see the referencing article"
    );
    let (status, page) = signed_in_page(&router, "reader", &uri).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !page.contains("Used Hero Title"),
        "a role without read rights on articles sees the used-in entry"
    );
}

/// The editor form renders the values it is given through the role's field policy. A role
/// without access to a hidden field gets the rest of the record, never the hidden value, even
/// when the caller hands the value in (as a re-rendered save does).
#[test]
fn editor_form_keeps_hidden_values_out_for_a_role_without_the_field() {
    const SECRET: &str = "render-hidden-secret";
    let registry = Registry::from_yaml(
        r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
      internal_notes: {type: text}
"#,
    )
    .unwrap();
    let policy = application::TypePolicy::from_permission(storage::RolePermission {
        role_slug: "limited".to_string(),
        record_type: "articles".to_string(),
        create_scope: storage::AccessScope::All,
        read_scope: storage::AccessScope::All,
        update_scope: storage::AccessScope::All,
        delete_scope: storage::AccessScope::None,
        publish_scope: storage::AccessScope::None,
        approve_scope: storage::AccessScope::None,
        request_review_scope: storage::AccessScope::None,
        field_rules: std::collections::BTreeMap::from([(
            "internal_notes".to_string(),
            storage::FieldAccess::Hidden,
        )]),
    });
    let readable: std::collections::HashSet<String> =
        std::iter::once("articles".to_string()).collect();
    let data = serde_json::json!({"title": "Shown", "internal_notes": SECRET});
    let html = super::editor::render_editor_with_policy(
        &registry,
        &Role::Custom("limited".to_string()),
        &readable,
        "articles",
        Some(&data),
        None,
        "csrf",
        &[],
        "",
        &policy,
        false,
        None,
    );
    assert!(html.contains("Shown"), "the readable field is missing");
    assert!(!html.contains(SECRET), "the form leaked a hidden value");
}

/// A custom role granted create on the media type may upload. The gate used the built-in role
/// rule, which refuses every custom role, so the grant was ignored.
#[tokio::test]
async fn custom_role_with_media_create_grant_can_upload() {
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
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    let password_hash = auth::hash_password("secret".to_string()).await.unwrap();
    repo.create_user(&storage::User {
        email: None,
        id: "u-uploader".to_string(),
        username: "uploader".to_string(),
        password_hash: password_hash.clone(),
        role: Role::Custom("uploader".to_string()),
        active: true,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    repo.upsert_role(storage::RoleDefinition {
        slug: "uploader".to_string(),
        name: "Uploader".to_string(),
        description: String::new(),
        is_system: false,
        is_admin: false,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    repo.upsert_role_permission(storage::RolePermission {
        role_slug: "uploader".to_string(),
        record_type: schema::MEDIA_TYPE.to_string(),
        create_scope: storage::AccessScope::All,
        read_scope: storage::AccessScope::All,
        update_scope: storage::AccessScope::None,
        delete_scope: storage::AccessScope::None,
        publish_scope: storage::AccessScope::None,
        approve_scope: storage::AccessScope::None,
        request_review_scope: storage::AccessScope::None,
        field_rules: std::collections::BTreeMap::new(),
    })
    .await
    .unwrap();
    let root = std::env::temp_dir().join(format!("seder-uploader-{}", std::process::id()));
    let service = Arc::new(
        application::ContentService::new(Arc::clone(&registry), Arc::clone(&repo))
            .with_media_store(
                application::media::MediaStore::new(&root, 1024)
                    .with_derivatives(application::media::DEFAULT_PRESETS)
                    .unwrap(),
            ),
    );
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        registry,
        graphql_schema,
        None,
        Some(AdminCredentials {
            username: "admin".to_string(),
            password_hash,
        }),
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);
    let login = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/admin/login")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from("username=uploader&password=secret"))
                .unwrap(),
        )
        .await
        .unwrap();
    let cookie = login
        .headers()
        .get(header::SET_COOKIE)
        .expect("uploader signs in")
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    // The media library page carries the CSRF token for the upload form.
    let page = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri("/admin/media")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(page.status(), StatusCode::OK);
    let page = String::from_utf8(
        to_bytes(page.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    let csrf = page
        .split_once("name='csrf_token' value='")
        .and_then(|(_, rest)| rest.split_once('\''))
        .unwrap()
        .0
        .to_string();
    let boundary = "b";
    let png: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x03\0\0\0\x02\x08\x06\0\0\0";
    let mut body = format!(
        "--{boundary}\r\ncontent-disposition: form-data; name=\"csrf_token\"\r\n\r\n{csrf}\r\n\
         --{boundary}\r\ncontent-disposition: form-data; name=\"kind\"\r\n\r\nimage\r\n\
         --{boundary}\r\ncontent-disposition: form-data; name=\"file\"; filename=\"a.png\"\r\n\
         content-type: image/png\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(png);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let response = router
        .clone()
        .oneshot(
            HttpRequest::builder()
                .method("POST")
                .uri("/admin/media/upload")
                .header(header::COOKIE, &cookie)
                .header(
                    header::CONTENT_TYPE,
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .header(header::ACCEPT, "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let reply = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert_ne!(
        status,
        StatusCode::FORBIDDEN,
        "the media create grant was ignored: {}",
        String::from_utf8_lossy(&reply)
    );
    let stored = service
        .draft_records(schema::MEDIA_TYPE, 10, 0)
        .await
        .unwrap();
    assert_eq!(
        stored.len(),
        1,
        "the upload was not stored: {}",
        String::from_utf8_lossy(&reply)
    );
}

#[tokio::test]
async fn epic7_dashboard_kpis_exceed_200_forms_inbox_paginates_and_embedded_public_html() {
    use application::ContentService;
    use serde_json::json;
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: { type: text, required: true }
forms:
  contact:
    name: Contact
    fields:
      message: { type: text, required: true }
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repo: Arc<dyn storage::Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = Arc::new(ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));

    // 1. Seed 210 articles (> 200 old dashboard cap): 105 published, 105 draft.
    let mut first_published_id = String::new();
    for i in 0..210usize {
        let rec = service
            .create_draft("articles", json!({ "title": format!("Story {i:03}") }))
            .await
            .unwrap();
        if i < 105 {
            assert!(service.publish(&rec.id).await.unwrap());
            if first_published_id.is_empty() {
                first_published_id = rec.id;
            }
        }
    }

    // 2. Seed 30 form submissions (exceeds 25-per-page inbox pagination).
    for i in 0..30usize {
        repo.create_form_submission(
            &storage::FormSubmission {
                id: format!("sub-{i:03}"),
                form_key: "contact".into(),
                data: json!({ "message": format!("Submission number {i:02}") }),
                status: "unread".into(),
                submitted_at: format!("{}", 1_700_000_000 + i),
                ip_hash: None,
            },
            Vec::new(),
        )
        .await
        .unwrap();
    }

    // Use `./themes/default/templates/record.html` (absent in `crates/api/` cwd) to prove
    // the embedded default template fallback works without a `themes/` directory (`seder-5lw`).
    let graphql = crate::build_schema(Arc::clone(&registry), Arc::clone(&service));
    let state = AppState::new(
        Arc::clone(&service),
        Arc::clone(&registry),
        graphql,
        None,
        None,
        PathBuf::from("./themes/default/templates/record.html"),
        false,
    );
    let admin_user = storage::User {
        id: "admin-epic7".into(),
        username: "admin".into(),
        email: None,
        password_hash: "unused".into(),
        role: storage::Role::Admin,
        active: true,
        created_at: "1".into(),
        updated_at: "1".into(),
    };
    repo.bootstrap_admin(&admin_user).await.unwrap();
    let (raw_token, _) = crate::auth::create_browser_session(repo.as_ref(), &admin_user.id)
        .await
        .unwrap();
    let cookie = format!("seder_session={raw_token}");
    let app = auth_router(state, false);

    // Dashboard displays exact 210 total and 105 published KPIs.
    let dash_res = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri("/admin/dashboard")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dash_res.status(), StatusCode::OK);
    let dash_html = String::from_utf8(
        to_bytes(dash_res.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(
        dash_html.contains(">210<"),
        "dashboard must show exact 210 total KPI, not 200 cap"
    );
    assert!(
        dash_html.contains(">105<"),
        "dashboard must show exact 105 published KPI"
    );

    // Forms inbox paginates 30 submissions across Page 1 of 2 and Page 2 of 2.
    let inbox_p2 = app
        .clone()
        .oneshot(
            HttpRequest::builder()
                .uri("/admin/forms/contact?page=2")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(inbox_p2.status(), StatusCode::OK);
    let inbox_html = String::from_utf8(
        to_bytes(inbox_p2.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(
        inbox_html.contains("Page 2 of 2"),
        "forms inbox must paginate cleanly across pages"
    );

    // Public HTML route succeeds with embedded fallback template (`seder-5lw`).
    let public_res = app
        .oneshot(
            HttpRequest::builder()
                .uri(format!("/articles/{first_published_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        public_res.status(),
        StatusCode::OK,
        "standalone binary without themes/ dir must render embedded fallback template"
    );
    let public_html = String::from_utf8(
        to_bytes(public_res.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(public_html.contains("Story 000"));
}

/// A withdrawal is announced to everybody who reads the collection, and the page of the
/// withdrawn record says where it is used. Running a source is for administrators.
#[tokio::test]
async fn withdrawn_source_items_are_announced_and_dismissed() {
    let registry = Arc::new(
        Registry::from_yaml(
            "collections:\n  ships:\n    name: Ships\n    singular_name: Ship\n    fields:\n      title: { type: text }\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: { type: text }\n      ship: { type: relation, to: ships }\nsources:\n  fleet:\n    type: ships\n    url: http://127.0.0.1:9/ships\n    every: 1h\n    map: { id: id, title: name }\n",
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    let mut cookies = Vec::new();
    for (id, role) in [
        ("u-admin", Role::Admin),
        ("u-editor", Role::Editor),
        ("u-viewer", Role::Viewer),
    ] {
        repo.create_user(&storage::User {
            email: None,
            id: id.to_string(),
            username: id.to_string(),
            password_hash: "hash".to_string(),
            role,
            active: true,
            created_at: "1".to_string(),
            updated_at: "1".to_string(),
        })
        .await
        .unwrap();
        cookies.push(
            auth::create_browser_session(repo.as_ref(), id)
                .await
                .unwrap(),
        );
    }
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let ship = service
        .create_draft("ships", serde_json::json!({"title": "<b>Falcon"}))
        .await
        .unwrap();
    let article = service
        .create_draft(
            "articles",
            serde_json::json!({"title": "Kessel run", "ship": ship.id}),
        )
        .await
        .unwrap();
    repo.save_source_item(
        "fleet",
        &storage::SourceItem {
            external_id: "10".into(),
            record_id: ship.id.clone(),
            missing_since: Some(5),
            withdrawn_revision: Some(1),
            acknowledged: false,
        },
    )
    .await
    .unwrap();
    repo.claim_source_run("fleet", "test", 1, 2).await.unwrap();
    let report =
        serde_json::json!({"held": 7, "held_labels": ["<i>Wing"], "error": null}).to_string();
    repo.finish_source_run("fleet", "test", 2, &report)
        .await
        .unwrap();
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        service,
        registry,
        graphql_schema,
        None,
        None,
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../themes/default/templates/record.html"),
        false,
    );
    let router = auth_router(state, false);
    let send = |user: usize, method: &'static str, path: String| {
        let router = router.clone();
        let (cookie, csrf) = cookies[user].clone();
        async move {
            let request = HttpRequest::builder()
                .method(method)
                .uri(path)
                .header(header::COOKIE, format!("seder_session={cookie}"))
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(format!("csrf_token={csrf}")))
                .unwrap();
            let response = router.oneshot(request).await.unwrap();
            let status = response.status();
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            (status, String::from_utf8_lossy(&body).into_owned())
        }
    };
    let (admin, editor, viewer) = (0, 1, 2);
    let dashboard = || String::from("/admin/dashboard");
    let dismiss = || format!("/admin/settings/sources/fleet/dismiss/{}", ship.id);
    let sources = || String::from("/admin/settings/sources");

    let (_, page) = send(viewer, "GET", dashboard()).await;
    assert!(page.contains("No longer in fleet") && page.contains("&lt;b&gt;Falcon"));
    assert!(!page.contains("/dismiss/"), "a viewer cannot dismiss");
    assert!(
        !page.contains("7 items disappeared"),
        "only administrators confirm"
    );
    let (_, page) = send(admin, "GET", dashboard()).await;
    assert!(page.contains("7 items disappeared"));

    let (_, page) = send(editor, "GET", format!("/admin/records/{}/edit", ship.id)).await;
    assert!(page.contains("Used in") && page.contains("Kessel run"));
    assert!(page.contains("The source fleet fills this record"));

    let path = format!("/admin/records/{}/edit", article.id);
    let (_, page) = send(editor, "GET", path).await;
    assert!(page.contains("Withdrawn: \\u003cb>Falcon"));

    let (status, page) = send(admin, "GET", sources()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("Withdraw them") && page.contains("&lt;i&gt;Wing"));
    for (method, path) in [
        ("GET", sources()),
        ("POST", format!("{}/fleet/sync", sources())),
    ] {
        assert_eq!(send(editor, method, path).await.0, StatusCode::FORBIDDEN);
    }

    assert_eq!(
        send(viewer, "POST", dismiss()).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send(editor, "POST", dismiss()).await.0,
        StatusCode::SEE_OTHER
    );
    let (_, page) = send(viewer, "GET", dashboard()).await;
    assert!(!page.contains("No longer in fleet"));
}
