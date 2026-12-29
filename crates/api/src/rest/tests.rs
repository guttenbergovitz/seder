use super::records::CreatePayload;
use super::*;
use crate::admin::auth_router;
use crate::graphql::{MutationRoot, QueryRoot};
use async_graphql::{EmptySubscription, Schema};
use axum::{
    body::{to_bytes, Body},
    http::Request,
};
use schema::Registry;
use std::{path::PathBuf, sync::Arc};
use storage::{sqlite::SqliteRepository, Repository, Role, User};
use tower::ServiceExt;

async fn setup() -> (Router, Arc<dyn Repository>, String, String, String) {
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
    fields:
      title: {type: text, required: true, max_length: 80}
      slug: {type: slug, uses: title}
      topic: {type: relation, to: topics}
      priority: {type: integer}
taxonomies:
  topics:
    name: Topics
    singular_name: Topic
    fields:
      name: {type: text, required: true}
singletons:
  site_settings:
    name: Site settings
    singular_name: Site settings
    fields:
      site_name: {type: text, required: true}
"#,
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        service,
        Arc::clone(&registry),
        gql,
        Some("legacy-graphql-secret".to_string()),
        None,
        PathBuf::new(),
        false,
    );
    let app = auth_router(state, false);

    let mut tokens = Vec::new();
    for (id, name, role) in [
        ("u-admin", "admin", Role::Admin),
        ("u-editor", "editor", Role::Editor),
        ("u-viewer", "viewer", Role::Viewer),
    ] {
        repo.create_user(&User {
            email: None,
            id: id.into(),
            username: name.into(),
            password_hash: "hash".into(),
            role,
            active: true,
            created_at: "0".into(),
            updated_at: "0".into(),
        })
        .await
        .unwrap();
        let (_, raw) = auth::create_user_api_token(repo.as_ref(), id, name, None, None)
            .await
            .unwrap();
        tokens.push(raw);
    }
    (
        app,
        repo,
        tokens[0].clone(),
        tokens[1].clone(),
        tokens[2].clone(),
    )
}

async fn send_json(app: &Router, req: Request<Body>) -> (StatusCode, HeaderMap, Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, headers, body)
}

#[tokio::test]
async fn rest_enforces_visibility_roles_validation_and_queries() {
    let (app, _, admin_tok, editor_tok, viewer_tok) = setup().await;

    // 1. Legacy GRAPHQL_ADMIN_TOKEN is NOT accepted on /api/v1 (ADR 0066).
    let (status, headers, body) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/topics")
            .header(header::AUTHORIZATION, "Bearer legacy-graphql-secret")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{"name":"Nope"}}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(headers[header::CONTENT_TYPE], "application/problem+json");
    assert_eq!(body["status"], 401);

    // 2. Viewer cannot create content (403 Forbidden).
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/topics")
            .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{"name":"Nope"}}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 3. Editor creates a published topic and a draft article.
    let (status, _, topic) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/topics")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{"name":"Rust"},"publish":true}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let topic_id = topic["id"].as_str().unwrap().to_string();

    let (status, _, draft) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"data": {"title": "Draft only", "topic": topic_id, "priority": 2}})
                    .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let article_id = draft["id"].as_str().unwrap().to_string();

    // 4. Draft is hidden from public reads, visible with ?draft=true for Viewer.
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/articles/{article_id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, headers, draft_read) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/articles/{article_id}?draft=true"))
            .header(header::AUTHORIZATION, format!("Bearer {viewer_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(draft_read["data"]["title"], "Draft only");

    // 5. Validation error returns 422 application/problem+json with structured errors.
    let (status, headers, invalid) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{}}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(headers[header::CONTENT_TYPE], "application/problem+json");
    assert!(invalid["errors"].as_array().is_some_and(|e| !e.is_empty()));

    // 6. Publish article, then query via list + inverse references_id + sort.
    let (status, _, pub_res) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri(format!("/api/v1/content/articles/{article_id}/publish"))
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(pub_res["published"], true);

    let (status, _, list) = send_json(
        &app,
        Request::builder()
            .uri(format!(
                "/api/v1/content/articles?references_id={topic_id}&sort=-priority&limit=5"
            ))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["meta"]["count"], 1);
    assert_eq!(list["items"][0]["id"], article_id);

    // 7. Editor cannot delete (403); Admin gets 409 Conflict when deleting referenced topic.
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("DELETE")
            .uri(format!("/api/v1/content/topics/{topic_id}"))
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _, conflict) = send_json(
        &app,
        Request::builder()
            .method("DELETE")
            .uri(format!("/api/v1/content/topics/{topic_id}"))
            .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(conflict["status"], 409);

    // 8. Admin deletes article (204), then deletes unreferenced topic (204).
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("DELETE")
            .uri(format!("/api/v1/content/articles/{article_id}"))
            .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("DELETE")
            .uri(format!("/api/v1/content/topics/{topic_id}"))
            .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // 9. Singleton public endpoint returns 404 until published, then 200.
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/singletons/site_settings")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/site_settings")
            .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"site_name":"Seder"},"publish":true}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, _, singleton) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/singletons/site_settings")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(singleton["data"]["site_name"], "Seder");
}

#[tokio::test]
async fn slug_uniqueness_visibility_changes_and_id_compatibility() {
    let (app, _, _, editor_tok, _) = setup().await;

    // 1. Draft slug is hidden from public lookup, yet blocks a duplicate draft.
    let (status, _, first) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"Hello World","slug":"hello-world"}}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let first_id = first["id"].as_str().unwrap().to_string();

    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/articles/by-slug/hello-world")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _, conflict) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"Another","slug":"hello-world"}}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(conflict["errors"][0]["path"], "slug");

    // 2. Same slug in a different locale is allowed.
    let (status, _, pl_doc) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"Witaj","slug":"hello-world"},"locale":"pl","publish":true}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let pl_id = pl_doc["id"].as_str().unwrap().to_string();

    // 3. Publish first record -> resolves by slug (unlocalised) AND by ID.
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri(format!("/api/v1/content/articles/{first_id}/publish"))
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, by_slug) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/articles/by-slug/hello-world")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(by_slug["id"], first_id);

    let (status, _, pl_by_slug) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/articles/by-slug/hello-world?locale=pl")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(pl_by_slug["id"], pl_id);

    // GraphQL getDocumentBySlug and getDocument(id) both resolve the same record.
    let (status, _, gql_res) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/graphql")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"query":"query {{ bySlug: getDocumentBySlug(type: \"articles\", slug: \"hello-world\") {{ id }} byId: getDocument(id: \"{first_id}\") {{ id }} }}"}}"#
                )))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(gql_res["data"]["bySlug"]["id"], first_id);
    assert_eq!(gql_res["data"]["byId"]["id"], first_id);

    // 4. Changing draft slug keeps published slug live until republished;
    // another record cannot hijack the still-live published slug.
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/content/articles/{first_id}"))
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"Hello World","slug":"renamed-slug"}}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, hijack) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"Hijack","slug":"hello-world"}}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(hijack["errors"][0]["path"], "slug");

    // Publish renamed slug -> new slug resolves, old slug leads to it (ADR 0105), ID still works.
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri(format!("/api/v1/content/articles/{first_id}/publish"))
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, headers, _) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/articles/by-slug/hello-world?expand=topic")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(
        headers[header::LOCATION],
        "/api/v1/content/articles/by-slug/renamed-slug?expand=topic"
    );

    let (status, _, renamed) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/articles/by-slug/renamed-slug")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(renamed["id"], first_id);

    let (status, _, by_id) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/articles/{first_id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(by_id["data"]["slug"], "renamed-slug");

    // 5. Type without a slug field returns 400 Bad Request on by-slug lookup.
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/topics/by-slug/rust")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn localisation_rest_and_graphql_policies_work_end_to_end() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
locales:
  default: en
  supported: [en, pt, pt-BR, pl]
  fallbacks:
    pt-BR: [pt, en]
    pl: [en]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: chain
      public_fallback: chain
    fields:
      title: {type: text, required: true, localized: true}
      subtitle: {type: text, localized: true}
      slug: {type: slug, uses: title, localized: true}
      views: {type: integer, default: 0}
  pages:
    name: Pages
    singular_name: Page
    localisation:
      mode: document
      fallback: chain
      public_fallback: none
    fields:
      title: {type: text, required: true}
      slug: {type: slug, uses: title}
      summary: {type: text}
singletons:
  site:
    name: Site
    singular_name: Site
    localisation:
      mode: fields
      fallback: default
      public_fallback: default
    fields:
      brand: {type: text, required: true}
      tagline: {type: text, localized: true}
"#,
        )
        .unwrap(),
    );
    schema::validate::validate_registry(&registry).unwrap();
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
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
        PathBuf::from("schema.yaml"),
        false,
    );

    let now = "1700000000";
    let editor = User {
        email: None,
        id: "u-loc-editor".to_string(),
        username: "loc-editor".to_string(),
        password_hash: auth::hash_password("editor-pass-123".to_string())
            .await
            .unwrap(),
        role: Role::Editor,
        active: true,
        created_at: now.to_string(),
        updated_at: now.to_string(),
    };
    repo.create_user(&editor).await.unwrap();
    let token = "seder_loc_editor_token".to_string();
    repo.create_api_token(&storage::ApiToken {
        id: "tok-loc-editor".to_string(),
        user_id: editor.id.clone(),
        name: "editor".to_string(),
        token_hash: auth::hash_token(&token),
        created_at: now.to_string(),
        revoked_at: None,
        role: None,
        expires_at: None,
    })
    .await
    .unwrap();

    let app = auth_router(state.clone(), false);

    // 1. Create and publish English article.
    let (status, _, created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"Hello","subtitle":"EN sub","views":7},"publish":true}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let article_id = created["id"].as_str().unwrap().to_string();

    // 2. Save & publish Portuguese overlay via REST.
    let (status, _, saved_pt) = send_json(
        &app,
        Request::builder()
            .method("PUT")
            .uri(format!(
                "/api/v1/content/articles/{article_id}/translations/pt"
            ))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"Olá","slug":"ola"},"publish":true}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved_pt["data"]["title"], "Olá");
    assert_eq!(saved_pt["data"]["subtitle"], "EN sub");
    assert_eq!(saved_pt["field_locales"]["title"], "pt");
    assert_eq!(saved_pt["field_locales"]["subtitle"], "en");

    // 3. Public REST read for `pt-BR` falls back through chain `pt-BR -> pt -> en`.
    let (status, _, pt_br) = send_json(
        &app,
        Request::builder()
            .uri(format!(
                "/api/v1/content/articles/{article_id}?locale=pt-BR"
            ))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(pt_br["data"]["title"], "Olá");
    assert_eq!(pt_br["data"]["subtitle"], "EN sub");
    assert_eq!(pt_br["data"]["views"], 7);
    assert_eq!(pt_br["requested_locale"], "pt-BR");

    // 4. By-slug lookup resolves Portuguese published slug and reports alternates.
    let (status, _, by_slug) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/articles/by-slug/ola?locale=pt")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(by_slug["id"], article_id);
    assert_eq!(by_slug["resolved_locale"], "pt");
    assert_eq!(by_slug["alternates"].as_array().unwrap().len(), 2);

    // 5. Document mode (`pages`, `public_fallback: none`): unpublished `pl` returns 404 publicly,
    // 200 with `draft=true` (authenticated), and 200 publicly after publishing `pl`.
    let (status, _, created_page) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/pages")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"About","summary":"EN only"},"publish":true}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let page_id = created_page["id"].as_str().unwrap().to_string();

    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/pages/{page_id}?locale=pl"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _, draft_pl) = send_json(
        &app,
        Request::builder()
            .uri(format!(
                "/api/v1/content/pages/{page_id}?locale=pl&draft=true"
            ))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(draft_pl["resolved_locale"], "en");

    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/content/pages/{page_id}/translations/pl"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{"title":"O nas"},"publish":false}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri(format!(
                "/api/v1/content/pages/{page_id}/translations/pl/publish"
            ))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, _, pub_pl) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/pages/{page_id}?locale=pl"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(pub_pl["resolved_locale"], "pl");
    assert_eq!(pub_pl["data"]["title"], "O nas");
    assert!(pub_pl["data"].get("summary").is_none());

    // 6. GraphQL `getDocument(id, locale)` resolves the published Polish edition.
    let gql = state
            .graphql_schema
            .execute(format!(
                r#"query {{ getDocument(id: "{page_id}", locale: "pl") {{ id resolvedLocale data alternates {{ locale slug isDefault }} }} }}"#
            ))
            .await;
    assert!(gql.errors.is_empty(), "{:?}", gql.errors);
    let gql_data = gql.data.into_json().unwrap();
    assert_eq!(gql_data["getDocument"]["resolvedLocale"], "pl");
    assert_eq!(gql_data["getDocument"]["data"]["title"], "O nas");
}

#[tokio::test]
async fn editorial_maturity_revisions_concurrency_permissions_and_audit() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  press_releases:
    name: Press releases
    singular_name: Press release
    permissions:
      publish: [admin]
      delete: [admin]
    fields:
      title: {type: text, required: true}
      body: {type: text}
"#,
        )
        .unwrap(),
    );
    schema::validate::validate_registry(&registry).unwrap();
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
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
        PathBuf::from("schema.yaml"),
        false,
    );

    let now = "1700000000";
    for (id, username, role, token_id, raw_token) in [
        (
            "u-em-admin",
            "em-admin",
            Role::Admin,
            "t-em-admin",
            "seder_em_admin",
        ),
        (
            "u-em-editor",
            "em-editor",
            Role::Editor,
            "t-em-editor",
            "seder_em_editor",
        ),
    ] {
        repo.create_user(&User {
            email: None,
            id: id.to_string(),
            username: username.to_string(),
            password_hash: auth::hash_password("pass-123456".to_string())
                .await
                .unwrap(),
            role,
            active: true,
            created_at: now.to_string(),
            updated_at: now.to_string(),
        })
        .await
        .unwrap();
        repo.create_api_token(&storage::ApiToken {
            id: token_id.to_string(),
            user_id: id.to_string(),
            name: username.to_string(),
            token_hash: auth::hash_token(raw_token),
            created_at: now.to_string(),
            revoked_at: None,
            role: None,
            expires_at: None,
        })
        .await
        .unwrap();
    }

    let app = auth_router(state, false);

    // 1. Collection permissions: editor can create draft, but CANNOT publish `press_releases`.
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/press_releases")
            .header(header::AUTHORIZATION, "Bearer seder_em_editor")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{"title":"Draft 1"},"publish":true}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _, created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/press_releases")
            .header(header::AUTHORIZATION, "Bearer seder_em_editor")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"Version 1","body":"First"},"publish":false}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let id = created["id"].as_str().unwrap().to_string();

    // 2. Read draft returns revision 1 in body and a strong body-hash ETag.
    let (status, headers, draft_body) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/press_releases/{id}?draft=true"))
            .header(header::AUTHORIZATION, "Bearer seder_em_editor")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(draft_body["revision"], 1);
    let draft_etag = headers.get(header::ETAG).unwrap().to_str().unwrap();
    let draft_etag_inner = draft_etag
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or("");
    let (rev_part, hash_part) = draft_etag_inner
        .split_once('-')
        .expect("draft ETag must have '<rev>-<hex>' format");
    assert_eq!(rev_part, "1");
    assert!(
        hash_part.len() == 16 && hash_part.bytes().all(|b| b.is_ascii_hexdigit()),
        "draft ETag should carry a 16-hex SHA-256 prefix, got {draft_etag}"
    );

    // 3. Optimistic concurrency: stale If-Match "99" fails with 409 Conflict; matching "1" succeeds -> rev 2.
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/content/press_releases/{id}"))
            .header(header::AUTHORIZATION, "Bearer seder_em_editor")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::IF_MATCH, "\"99\"")
            .body(Body::from(r#"{"data":{"title":"Stale","body":"Oops"}}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (status, _, updated) = send_json(
        &app,
        Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/content/press_releases/{id}"))
            .header(header::AUTHORIZATION, "Bearer seder_em_editor")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::IF_MATCH, "\"1\"")
            .body(Body::from(
                r#"{"data":{"title":"Version 2","body":"Second"}}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["data"]["title"], "Version 2");

    // 4. Revision history lists revisions 2 and 1; restoring revision 1 creates revision 3 (non-destructive).
    let (status, _, revs) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/press_releases/{id}/revisions"))
            .header(header::AUTHORIZATION, "Bearer seder_em_editor")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let rev_items = revs["items"].as_array().unwrap();
    assert_eq!(rev_items.len(), 2);
    assert_eq!(rev_items[0]["revision"], 2);
    assert_eq!(rev_items[1]["revision"], 1);

    let (status, _, restored) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri(format!(
                "/api/v1/content/press_releases/{id}/revisions/1/restore"
            ))
            .header(header::AUTHORIZATION, "Bearer seder_em_editor")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(restored["data"]["title"], "Version 1");

    let (status, _, revs_after) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/press_releases/{id}/revisions"))
            .header(header::AUTHORIZATION, "Bearer seder_em_editor")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(revs_after["items"].as_array().unwrap().len(), 3);

    // 5. Admin can publish `press_releases` and read the audit log; editor gets 403 on `/api/v1/audit`.
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri(format!("/api/v1/content/press_releases/{id}/publish"))
            .header(header::AUTHORIZATION, "Bearer seder_em_admin")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/audit")
            .header(header::AUTHORIZATION, "Bearer seder_em_editor")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _, audit) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/audit")
            .header(header::AUTHORIZATION, "Bearer seder_em_admin")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let actions: Vec<&str> = audit["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    assert!(actions.contains(&"create"), "{actions:?}");
    assert!(actions.contains(&"update"), "{actions:?}");
    assert!(actions.contains(&"restore"), "{actions:?}");
    assert!(actions.contains(&"publish"), "{actions:?}");
}

#[tokio::test]
async fn integration_json_field_and_constants_contract() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
locales:
  default: en
  supported: [en, pl]
collections:
  products:
    name: Products
    singular_name: Product
    localisation:
      mode: fields
      fallback: default
      public_fallback: default
    constants:
      layout: product-detail
      schema_version: 2
    fields:
      title: {type: text, required: true, localized: true}
      sync_meta:
        type: json
        shape: object
        write: api
        max_bytes: 256
        max_depth: 3
        localized: true
"#,
        )
        .unwrap(),
    );
    schema::validate::validate_registry(&registry).unwrap();
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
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
        PathBuf::from("schema.yaml"),
        false,
    );

    let now = "1700000000";
    repo.create_user(&User {
        email: None,
        id: "u-json-ed".to_string(),
        username: "json-ed".to_string(),
        password_hash: auth::hash_password("pass-123456".to_string())
            .await
            .unwrap(),
        role: Role::Editor,
        active: true,
        created_at: now.to_string(),
        updated_at: now.to_string(),
    })
    .await
    .unwrap();
    repo.create_api_token(&storage::ApiToken {
        id: "t-json-ed".to_string(),
        user_id: "u-json-ed".to_string(),
        name: "editor".to_string(),
        token_hash: auth::hash_token("seder_json_ed"),
        created_at: now.to_string(),
        revoked_at: None,
        role: None,
        expires_at: None,
    })
    .await
    .unwrap();

    let app = auth_router(state.clone(), false);

    // 1. Reject wrong JSON shape (array instead of object) and excessive depth (> 3).
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/products")
            .header(header::AUTHORIZATION, "Bearer seder_json_ed")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"Widget","sync_meta":[1,2,3]}}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/products")
            .header(header::AUTHORIZATION, "Bearer seder_json_ed")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"Widget","sync_meta":{"a":{"b":{"c":{"d":1}}}}}}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // 2. Valid API write succeeds and exposes `constants` in REST, GraphQL, and templates.
    let (status, _, created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/products")
            .header(header::AUTHORIZATION, "Bearer seder_json_ed")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"Widget","sync_meta":{"sku":"W-1","tier":1}},"publish":true}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(created["constants"]["layout"], "product-detail");
    assert_eq!(created["constants"]["schema_version"], 2);
    let id = created["id"].as_str().unwrap().to_string();

    // 3. `sync_meta` participates in field-level localisation.
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/content/products/{id}/translations/pl"))
            .header(header::AUTHORIZATION, "Bearer seder_json_ed")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"Widżet","sync_meta":{"sku":"W-1-PL"}},"publish":true}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 4. GraphQL exposes `constants` and localised `sync_meta`.
    let gql = state
        .graphql_schema
        .execute(format!(
            r#"query {{ getDocument(id: "{id}", locale: "pl") {{ data constants }} }}"#
        ))
        .await;
    assert!(gql.errors.is_empty(), "{:?}", gql.errors);
    let gql_json = gql.data.into_json().unwrap();
    assert_eq!(
        gql_json["getDocument"]["data"]["sync_meta"]["sku"],
        "W-1-PL"
    );
    assert_eq!(
        gql_json["getDocument"]["constants"]["layout"],
        "product-detail"
    );

    // 5. MiniJinja templates receive `constants`.
    let pub_rec = service
        .public_record_view_localized(&id, Some("en"))
        .await
        .unwrap()
        .unwrap();
    let rendered = service
        .render_composition(
            "{{ constants.layout }}:{{ constants.schema_version }}:{{ record.data.sync_meta.sku }}",
            &pub_rec.record,
            application::RenderMode::Published,
        )
        .await
        .unwrap();
    assert_eq!(rendered, "product-detail:2:W-1");
}

#[tokio::test]
async fn location_field_rest_graphql_and_template_contract() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  venues:
    name: Venues
    singular_name: Venue
    fields:
      name: {type: text, required: true}
      location: {type: location, required: true}
"#,
        )
        .unwrap(),
    );
    schema::validate::validate_registry(&registry).unwrap();
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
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
        PathBuf::from("schema.yaml"),
        false,
    );
    let now = "1700000000";
    repo.create_user(&User {
        email: None,
        id: "u-loc-1".to_string(),
        username: "loc-ed".to_string(),
        password_hash: auth::hash_password("pass-123456".to_string())
            .await
            .unwrap(),
        role: Role::Editor,
        active: true,
        created_at: now.to_string(),
        updated_at: now.to_string(),
    })
    .await
    .unwrap();
    repo.create_api_token(&storage::ApiToken {
        id: "t-loc-1".to_string(),
        user_id: "u-loc-1".to_string(),
        name: "editor".to_string(),
        token_hash: auth::hash_token("seder_loc_1"),
        created_at: now.to_string(),
        revoked_at: None,
        role: None,
        expires_at: None,
    })
    .await
    .unwrap();

    let app = auth_router(state, false);

    // Out-of-bounds latitude fails with 422.
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/venues")
            .header(header::AUTHORIZATION, "Bearer seder_loc_1")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"name":"Bad","location":{"lat":120.0,"lng":18.6}}}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // Valid location saves, publishes, and renders via the `location` template filter.
    let (status, _, created) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/venues")
                .header(header::AUTHORIZATION, "Bearer seder_loc_1")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"data":{"name":"Town Hall","location":{"lat":54.352,"lng":18.6466,"label":"Gdańsk Town Hall","address":"Długa 46"}},"publish":true}"#,
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let id = created["id"].as_str().unwrap();

    let pub_rec = service.public_record(id).await.unwrap().unwrap();
    let html = service
        .render_composition(
            "{{ record.data.location | location }}",
            &pub_rec,
            application::RenderMode::Published,
        )
        .await
        .unwrap();
    assert!(html.contains("openstreetmap.org/?mlat=54.352000"));
    assert!(html.contains("Gdańsk Town Hall"));
    assert!(html.contains("<figcaption>Długa 46</figcaption>"));
}

#[tokio::test]
async fn fulltext_search_and_autocomplete_contract() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true, searchable: true}
      slug: {type: slug, uses: title, searchable: true}
      body: {type: richtext, searchable: true}
      internal_note: {type: text, searchable: false}
"#,
        )
        .unwrap(),
    );
    let repo = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::<SqliteRepository>::clone(&repo),
    ));
    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        Arc::clone(&registry),
        gql,
        None,
        None,
        PathBuf::new(),
        false,
    );
    let app = auth_router(state, false);

    // 1. Draft-only article: hidden from public search, visible in draft search.
    let draft = service
            .create_draft(
                "articles",
                serde_json::json!({
                    "title": "Gdańsk Shipyard Guide",
                    "body": {
                        "type": "doc",
                        "content": [
                            { "type": "paragraph", "content": [{ "type": "text", "text": "Cranes and Baltic architecture." }] }
                        ]
                    },
                    "internal_note": "secret_unindexed_keyword"
                }),
            )
            .await
            .unwrap();

    let (status, _, empty_public) = send_json(
        &app,
        Request::builder()
            .method("GET")
            .uri("/api/v1/search?q=baltic")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(empty_public["results"].as_array().unwrap().is_empty());

    let draft_hits = service
        .search(
            "baltic",
            None,
            None,
            application::SearchScope::Draft,
            false,
            10,
        )
        .await
        .unwrap();
    assert_eq!(draft_hits.len(), 1);
    assert_eq!(draft_hits[0].id, draft.id);

    // 2. Publish: searchable richtext & diacritic-insensitive prefix autocomplete work.
    service.publish(&draft.id).await.unwrap();

    let (status, _, full_res) = send_json(
        &app,
        Request::builder()
            .method("GET")
            .uri("/api/v1/search?q=architecture&type=articles")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(full_res["results"].as_array().unwrap().len(), 1);
    assert_eq!(full_res["results"][0]["id"], draft.id);

    // Diacritic-insensitive prefix autocomplete (`gdan` -> `Gdańsk Shipyard Guide`).
    let (status, _, suggest_res) = send_json(
        &app,
        Request::builder()
            .method("GET")
            .uri("/api/v1/search/suggest?q=gdan")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(suggest_res["suggestions"].as_array().unwrap().len(), 1);
    assert_eq!(
        suggest_res["suggestions"][0]["title"],
        "Gdańsk Shipyard Guide"
    );

    // 3. Non-searchable field is excluded from index.
    let (_, _, secret_res) = send_json(
        &app,
        Request::builder()
            .method("GET")
            .uri("/api/v1/search?q=secret_unindexed_keyword")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert!(secret_res["results"].as_array().unwrap().is_empty());

    // 4. Unpublish removes from public search index.
    service.unpublish(&draft.id).await.unwrap();
    let (_, _, after_unpub) = send_json(
        &app,
        Request::builder()
            .method("GET")
            .uri("/api/v1/search?q=architecture")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert!(after_unpub["results"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn forms_rest_validation_honeypot_and_storage_contract() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
forms:
  contact:
    name: Contact form
    submit_label: Send
    confirmation: Thanks!
    honeypot: website
    fields:
      name: {type: text, required: true, max_length: 80}
      email: {type: email, required: true}
      message: {type: textarea, required: true, max_length: 2000}
"#,
        )
        .unwrap(),
    );
    let repo = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::<SqliteRepository>::clone(&repo),
    ));
    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        Arc::clone(&registry),
        gql,
        None,
        None,
        PathBuf::new(),
        false,
    );
    let app = auth_router(state, false);

    // 1. Fetch public form definition.
    let (status, _, def) = send_json(
        &app,
        Request::builder()
            .method("GET")
            .uri("/api/v1/forms/contact")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(def["name"], "Contact form");
    assert_eq!(def["honeypot"], "website");

    // 2. Invalid submission returns 422 RFC 9457 with per-field errors.
    let (status, _, invalid) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/forms/contact/submissions")
            .header(header::CONTENT_TYPE, "application/json")
            .header("x-forwarded-for", "198.51.100.10")
            .body(Body::from(
                r#"{"data":{"name":"Ada","email":"not-an-email"}}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(invalid["errors"].as_array().unwrap().len() >= 2);

    // 3. Honeypot submission returns 202 Accepted without storing.
    let (status, _, _) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/forms/contact/submissions")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-forwarded-for", "198.51.100.11")
                .body(Body::from(
                    r#"{"data":{"name":"Bot","email":"bot@spam.test","message":"Buy","website":"http://spam"}}"#,
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(
        service.count_form_submissions("contact").await.unwrap(),
        (0, 0)
    );

    // 4. Valid submission persists as unread.
    let (status, _, created) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/forms/contact/submissions")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-forwarded-for", "198.51.100.12")
                .body(Body::from(
                    r#"{"data":{"name":"Ada Lovelace","email":"ada@example.com","message":"Hello Seder!"}}"#,
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(created["message"], "Thanks!");
    let id = created["id"].as_str().unwrap();
    assert_eq!(
        service.count_form_submissions("contact").await.unwrap(),
        (1, 1)
    );

    service
        .set_form_submission_status("contact", id, "read")
        .await
        .unwrap();
    assert_eq!(
        service.count_form_submissions("contact").await.unwrap(),
        (1, 0)
    );
    service.delete_form_submission("contact", id).await.unwrap();
    assert_eq!(
        service.count_form_submissions("contact").await.unwrap(),
        (0, 0)
    );
}

#[tokio::test]
async fn custom_roles_ownership_and_field_permissions_contract() {
    let (app, repo, _admin_token, _editor_token, _viewer_token) = setup().await;

    // 1. Define a custom `copywriter` role with own-only access and field rules.
    repo.upsert_role(storage::RoleDefinition {
        slug: "copywriter".to_string(),
        name: "Copywriter".to_string(),
        description: "Drafts own articles without editing slugs or internal body.".to_string(),
        is_system: false,
        is_admin: false,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();

    let mut field_rules = std::collections::BTreeMap::new();
    field_rules.insert("slug".to_string(), storage::FieldAccess::ReadOnly);
    field_rules.insert("priority".to_string(), storage::FieldAccess::Hidden);
    repo.upsert_role_permission(storage::RolePermission {
        role_slug: "copywriter".to_string(),
        record_type: "articles".to_string(),
        create_scope: storage::AccessScope::Own,
        read_scope: storage::AccessScope::Own,
        update_scope: storage::AccessScope::Own,
        delete_scope: storage::AccessScope::None,
        publish_scope: storage::AccessScope::None,
        approve_scope: storage::AccessScope::None,
        request_review_scope: storage::AccessScope::None,
        field_rules,
    })
    .await
    .unwrap();

    let mut tokens = Vec::new();
    for (id, username) in [("u-copy-a", "alice_copy"), ("u-copy-b", "bob_copy")] {
        repo.create_user(&User {
            email: None,
            id: id.to_string(),
            username: username.to_string(),
            password_hash: "unused".to_string(),
            role: Role::Custom("copywriter".to_string()),
            active: true,
            created_at: "1".to_string(),
            updated_at: "1".to_string(),
        })
        .await
        .unwrap();
        let (_, raw) = auth::create_user_api_token(repo.as_ref(), id, "rest", None, None)
            .await
            .unwrap();
        tokens.push(raw);
    }
    let alice_token = &tokens[0];
    let bob_token = &tokens[1];

    // 2. Alice creates an article (leaving read-only slug unset so auto-slug runs).
    let (status, _, created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {alice_token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{"title":"Alice Draft"}}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_string();
    assert!(created["data"].get("priority").is_none());

    // 3. Alice can read her own draft; Bob receives 403 due to `read = own`.
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/articles/{id}?draft=true"))
            .header(header::AUTHORIZATION, format!("Bearer {alice_token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/articles/{id}?draft=true"))
            .header(header::AUTHORIZATION, format!("Bearer {bob_token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 4. Alice cannot mutate read-only `slug` (403), nor delete or publish (403).
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/content/articles/{id}"))
            .header(header::AUTHORIZATION, format!("Bearer {alice_token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"Alice Draft","slug":"tampered-slug"}}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 5. Alice can update `title` while keeping `slug` unchanged.
    let (status, _, updated) = send_json(
        &app,
        Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/content/articles/{id}"))
            .header(header::AUTHORIZATION, format!("Bearer {alice_token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{"title":"Alice Revised"}}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {updated}");
    assert_eq!(updated["data"]["title"], "Alice Revised");

    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("DELETE")
            .uri(format!("/api/v1/content/articles/{id}"))
            .header(header::AUTHORIZATION, format!("Bearer {alice_token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn locale_aware_fulltext_search_and_autocomplete_contract() {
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
      title: {type: text, required: true, localized: true, searchable: true}
      slug: {type: slug, uses: title, localized: true}
      summary: {type: textarea, localized: true, searchable: true}
"#,
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        Arc::clone(&registry),
        gql,
        None,
        None,
        PathBuf::new(),
        false,
    );
    let app = auth_router(state, false);

    // 1. Create and publish an English base article.
    let rec = service
        .create_draft(
            "articles",
            json!({
                "title": "Baltic Lighthouse",
                "summary": "A coastal guide to northern harbours."
            }),
        )
        .await
        .unwrap();
    assert!(service.publish(&rec.id).await.unwrap());

    // 2. Save and publish a Polish translation.
    service
        .save_translation(
            &rec.id,
            "pl",
            json!({
                "title": "Latarnia Morska w Gdańsku",
                "summary": "Przewodnik po portach Bałtyku."
            }),
        )
        .await
        .unwrap();
    assert!(service.publish_translation(&rec.id, "pl").await.unwrap());

    // 3. Polish search matches Polish translation with Polish title and locale.
    let (status, _, pl_res) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/search?q=latarnia&locale=pl")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {pl_res}");
    let items = pl_res["results"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["locale"], "pl");
    assert_eq!(items[0]["title"], "Latarnia Morska w Gdańsku");

    // 4. English search does NOT return Polish-only terms.
    let (status, _, en_miss) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/search?q=latarnia&locale=en")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(en_miss["results"].as_array().unwrap().len(), 0);

    // 5. Diacritic-insensitive prefix autocomplete works for Polish (`gdans` -> `Gdańsku`).
    let (status, _, suggest) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/search/suggest?q=gdans&locale=pl")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {suggest}");
    let suggestions = suggest["suggestions"].as_array().unwrap();
    assert_eq!(suggestions.len(), 1);
    assert_eq!(suggestions[0]["title"], "Latarnia Morska w Gdańsku");

    // 6. Unpublishing Polish removes it from published Polish search without affecting English.
    assert!(service.unpublish_translation(&rec.id, "pl").await.unwrap());
    let (_, _, after_unpub) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/search?q=latarnia&locale=pl")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(after_unpub["results"].as_array().unwrap().len(), 0);

    let (_, _, en_still_ok) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/search?q=lighthouse&locale=en")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(en_still_ok["results"].as_array().unwrap().len(), 1);
    assert_eq!(en_still_ok["results"][0]["title"], "Baltic Lighthouse");
}

#[tokio::test]
async fn signed_consumer_preview_token_and_redemption_contract() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
      slug: {type: slug, uses: title}
"#,
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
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
        None,
        PathBuf::new(),
        false,
    )
    .with_preview(
        crate::preview_token::PreviewConfig::from_env().with_template(Some(
            "https://preview.example.com/api/draft?token={token}&type={type}&id={id}&slug={slug}"
                .into(),
        )),
    );
    let app = auth_router(state, false);

    repo.create_user(&User {
        email: None,
        id: "u-editor".into(),
        username: "editor".into(),
        password_hash: "hash".into(),
        role: Role::Editor,
        active: true,
        created_at: "0".into(),
        updated_at: "0".into(),
    })
    .await
    .unwrap();
    let (_, editor_tok) =
        auth::create_user_api_token(repo.as_ref(), "u-editor", "editor", None, None)
            .await
            .unwrap();

    // Create an unpublished draft article.
    let (status, _, created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"Upcoming Release","slug":"upcoming-release"}}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap();

    // 1. Unauthenticated minting is rejected (401).
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri(format!("/api/v1/content/articles/{id}/preview-token"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 2. Public GET on the unpublished draft is still 404.
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/articles/{id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // 3. Editor mints a signed preview token and receives expanded consumer_url.
    let (status, headers, minted) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri(format!("/api/v1/content/articles/{id}/preview-token"))
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {minted}");
    assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
    let token = minted["token"].as_str().unwrap();
    assert!(minted["expires_at"].as_i64().unwrap() > 0);
    assert_eq!(
        minted["preview_api_url"].as_str().unwrap(),
        format!("/api/v1/preview/{token}")
    );
    let consumer_url = minted["consumer_url"].as_str().unwrap();
    assert!(consumer_url.starts_with("https://preview.example.com/api/draft?token="));
    assert!(consumer_url.contains("type=articles"));
    assert!(consumer_url.contains(&format!("id={id}")));
    assert!(consumer_url.contains("slug=upcoming-release"));

    // 4. Unauthenticated consumer redeems the signed token and receives the draft.
    let (status, headers, preview) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/preview/{token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {preview}");
    assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(preview["id"], id);
    assert_eq!(preview["data"]["title"], "Upcoming Release");

    // 5. Tampered token is rejected with 401.
    let tampered = format!("{token}x");
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/preview/{tampered}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 6. The issuer's role is reduced to one that cannot read the draft: the link stops showing it.
    repo.upsert_role(storage::RoleDefinition {
        slug: "no-read".into(),
        name: "No read".into(),
        description: String::new(),
        is_system: false,
        is_admin: false,
        created_at: "0".into(),
        updated_at: "0".into(),
    })
    .await
    .unwrap();
    repo.update_user("u-editor", Role::Custom("no-read".into()), true, "1")
        .await
        .unwrap();
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/preview/{token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a downgraded issuer must not see the draft"
    );

    // 7. The issuer is deactivated: the link is refused.
    repo.update_user("u-editor", Role::Editor, true, "2")
        .await
        .unwrap();
    repo.update_user("u-editor", Role::Editor, false, "3")
        .await
        .unwrap();
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/preview/{token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // Reactivation makes the issuer valid again, so the same link is checked against them again.
}

#[tokio::test]
async fn public_rest_supports_conditional_304_and_cache_control_constants() {
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    constants:
      cache_seconds: 120
    fields:
      title: {type: text, required: true}
      slug: {type: slug, uses: title}
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let graphql = crate::build_schema(Arc::clone(&registry), Arc::clone(&service));
    let state = crate::admin::AppState::new(
        service,
        registry,
        graphql,
        None,
        None,
        std::path::PathBuf::from("themes/default/templates/record.html"),
        false,
    );
    let runtime = Arc::new(crate::admin::settings::Runtime::new(state.clone(), None));
    let app = crate::admin::router(state, runtime, false);
    repo.create_user(&User {
        email: None,
        id: "u-editor".into(),
        username: "editor".into(),
        password_hash: "hash".into(),
        role: Role::Editor,
        active: true,
        created_at: "0".into(),
        updated_at: "0".into(),
    })
    .await
    .unwrap();
    let (_, token) = auth::create_user_api_token(repo.as_ref(), "u-editor", "editor", None, None)
        .await
        .unwrap();

    let (status, _, created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"Cacheable Post","slug":"cacheable-post"}}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let id = created["id"].as_str().unwrap();

    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri(format!("/api/v1/content/articles/{id}/publish"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 1. Public GET emits ETag, Vary: Accept, and per-type constants.cache_seconds.
    let (status, headers, _) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/articles/by-slug/cacheable-post")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers[header::CACHE_CONTROL],
        "public, max-age=120, stale-while-revalidate=600"
    );
    assert_eq!(headers[header::VARY], "Accept");
    let etag = headers[header::ETAG].to_str().unwrap().to_string();

    // 2. Conditional GET with matching ETag (and weak W/ ETag) returns 304 Not Modified.
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/content/articles/by-slug/cacheable-post")
                .header(header::IF_NONE_MATCH, format!("W/{etag}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(resp.headers()[header::ETAG], etag.as_str());
    let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    assert!(body.is_empty());

    // 3. Updating and re-publishing advances ETag so old If-None-Match gets 200 OK.
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/content/articles/{id}"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"Cacheable Post v2","slug":"cacheable-post"}}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri(format!("/api/v1/content/articles/{id}/publish"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, headers2, body2) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/articles/by-slug/cacheable-post")
            .header(header::IF_NONE_MATCH, etag.as_str())
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body2["data"]["title"], "Cacheable Post v2");
    assert_ne!(headers2[header::ETAG].to_str().unwrap(), etag);
}

#[tokio::test]
async fn public_rest_openapi_and_bounded_expand_contract() {
    let yaml = r#"
collections:
  teams:
    name: Teams
    singular_name: Team
    fields:
      name: { type: text, required: true }
  authors:
    name: Authors
    singular_name: Author
    fields:
      name: { type: text, required: true }
      team: { type: relation, to: teams }
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: { type: text, required: true }
      author: { type: relation, to: authors }
"#;
    let registry: Registry = serde_saphyr::from_str(yaml).unwrap();
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::new(registry.clone()),
        Arc::clone(&repo),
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
        std::path::PathBuf::from("themes/default/templates/record.html"),
        false,
    );
    let runtime = Arc::new(crate::admin::settings::Runtime::new(state.clone(), None));
    let app = crate::admin::router(state, runtime, false);
    repo.create_user(&User {
        email: None,
        id: "u-editor".into(),
        username: "editor".into(),
        password_hash: "hash".into(),
        role: Role::Editor,
        active: true,
        created_at: "0".into(),
        updated_at: "0".into(),
    })
    .await
    .unwrap();
    let (_, token) = auth::create_user_api_token(repo.as_ref(), "u-editor", "editor", None, None)
        .await
        .unwrap();

    // 1. OpenAPI 3.1 endpoint exposes typed schemas for declared collections.
    let (status, _, spec) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/openapi.json")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(spec["openapi"], "3.1.0");
    assert!(spec["components"]["schemas"]["ArticlesData"].is_object());

    // 2. Create & publish team -> author -> article chain.
    let (_, _, team) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/teams")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"name":"Editorial"},"publish":true}"#,
            ))
            .unwrap(),
    )
    .await;
    let team_id = team["id"].as_str().unwrap();

    let (_, _, author) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/authors")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(format!(
                r#"{{"data":{{"name":"Ada","team":"{team_id}"}},"publish":true}}"#
            )))
            .unwrap(),
    )
    .await;
    let author_id = author["id"].as_str().unwrap();

    let (_, _, article) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(format!(
                r#"{{"data":{{"title":"Deep Links","author":"{author_id}"}},"publish":true}}"#
            )))
            .unwrap(),
    )
    .await;
    let article_id = article["id"].as_str().unwrap();

    // 3. Without ?expand=, _expanded is omitted (backwards-compatible).
    let (status, _, plain) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/articles/{article_id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(plain.get("_expanded").is_none());

    // 4. With ?expand=author.team, depth-2 relations hydrate cleanly.
    let (status, _, expanded) = send_json(
        &app,
        Request::builder()
            .uri(format!(
                "/api/v1/content/articles/{article_id}?expand=author.team"
            ))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(expanded["_expanded"]["author"]["data"]["name"], "Ada");
    assert_eq!(
        expanded["_expanded"]["author"]["_expanded"]["team"]["data"]["name"],
        "Editorial"
    );
}

async fn review_setup() -> (Router, String, String) {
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
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        service,
        Arc::clone(&registry),
        gql,
        Some("legacy-graphql-secret".to_string()),
        None,
        PathBuf::new(),
        false,
    );
    let app = auth_router(state, false);
    let mut tokens = Vec::new();
    for (id, name, role) in [
        ("u-admin", "admin", Role::Admin),
        ("u-editor", "editor", Role::Editor),
    ] {
        repo.create_user(&User {
            email: None,
            id: id.into(),
            username: name.into(),
            password_hash: "hash".into(),
            role,
            active: true,
            created_at: "0".into(),
            updated_at: "0".into(),
        })
        .await
        .unwrap();
        let (_, raw) = auth::create_user_api_token(repo.as_ref(), id, name, None, None)
            .await
            .unwrap();
        tokens.push(raw);
    }
    (app, tokens[0].clone(), tokens[1].clone())
}

#[tokio::test]
async fn approval_workflow_rest_contract() {
    let (app, admin_token, editor_token) = review_setup().await;
    let post = |uri: String, token: &str, body: Body, json: bool| {
        let mut builder = Request::builder()
            .method("POST")
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {token}"));
        if json {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
        }
        builder.body(body).unwrap()
    };

    let (status, _, created) = send_json(
        &app,
        post(
            "/api/v1/content/articles".into(),
            &editor_token,
            Body::from(r#"{"data":{"title":"Needs review"}}"#),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_string();

    let (status, _, body) = send_json(
        &app,
        post(
            format!("/api/v1/content/articles/{id}/publish"),
            &editor_token,
            Body::empty(),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {body}");
    assert_eq!(body["title"], "Review required");

    let (status, _, body) = send_json(
        &app,
        post(
            format!("/api/v1/content/articles/{id}/review/request"),
            &editor_token,
            Body::empty(),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["status"], "in_review");

    let (status, _, _) = send_json(
        &app,
        post(
            format!("/api/v1/content/articles/{id}/review/approve"),
            &editor_token,
            Body::empty(),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _, body) = send_json(
        &app,
        post(
            format!("/api/v1/content/articles/{id}/review/approve"),
            &admin_token,
            Body::from(r#"{"note":"Looks right"}"#),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["status"], "approved");
    assert_eq!(body["decided_by"], "u-admin");

    let (status, _, body) = send_json(
        &app,
        post(
            format!("/api/v1/content/articles/{id}/publish"),
            &admin_token,
            Body::empty(),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    let (status, _, created) = send_json(
        &app,
        post(
            "/api/v1/content/articles".into(),
            &admin_token,
            Body::from(r#"{"data":{"title":"Self review"}}"#),
            true,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let own = created["id"].as_str().unwrap().to_string();
    let (status, _, _) = send_json(
        &app,
        post(
            format!("/api/v1/content/articles/{own}/review/request"),
            &admin_token,
            Body::empty(),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, body) = send_json(
        &app,
        post(
            format!("/api/v1/content/articles/{own}/review/approve"),
            &admin_token,
            Body::empty(),
            false,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "body: {body}");
}

#[tokio::test]
async fn publication_schedule_rest_contract() {
    let (app, admin_token, editor_token) = review_setup().await;
    let json_request = |method: &str, uri: String, token: &str, body: Value| {
        Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    };
    let (status, _, created) = send_json(
        &app,
        json_request(
            "POST",
            "/api/v1/content/articles".into(),
            &editor_token,
            json!({"data": {"title": "Scheduled"}}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_string();
    let (_, _, draft_body) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/articles/{id}?draft=true"))
            .header(header::AUTHORIZATION, format!("Bearer {editor_token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let revision: i64 = draft_body["revision"]
        .as_i64()
        .expect("draft revision in response body");
    let schedule_uri = format!("/api/v1/content/articles/{id}/schedule");

    let (status, _, current) = send_json(
        &app,
        Request::builder()
            .uri(&schedule_uri)
            .header(header::AUTHORIZATION, format!("Bearer {editor_token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {current}");
    assert!(current["publish_at"].is_null());
    let version = current["version"].as_i64().unwrap();
    assert_eq!(current["draft_revision"].as_i64(), Some(revision));

    let future = schema::value::rfc3339_from_unix(
        &(std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 3600)
            .to_string(),
    )
    .unwrap();
    let (status, _, body) = send_json(
        &app,
        json_request(
            "PUT",
            schedule_uri.clone(),
            &editor_token,
            json!({"revision": revision, "version": version, "publish_at": future}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "unapproved: {body}");

    send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri(format!("/api/v1/content/articles/{id}/review/request"))
            .header(header::AUTHORIZATION, format!("Bearer {editor_token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let (status, _, body) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri(format!("/api/v1/content/articles/{id}/review/approve"))
            .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");

    let (status, _, scheduled) = send_json(
        &app,
        json_request(
            "PUT",
            schedule_uri.clone(),
            &editor_token,
            json!({"revision": revision, "version": version, "publish_at": future}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {scheduled}");
    assert_eq!(scheduled["publish_at"], future);
    let next_version = scheduled["version"].as_i64().unwrap();
    assert!(next_version > version);

    let (status, _, stale) = send_json(
        &app,
        json_request(
            "PUT",
            schedule_uri.clone(),
            &editor_token,
            json!({"revision": revision, "version": version, "publish_at": null}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "stale version: {stale}");
    assert_eq!(stale["errors"]["draft_revision"].as_i64(), Some(revision));
    assert_eq!(stale["errors"]["version"].as_i64(), Some(next_version));

    let (status, _, cleared) = send_json(
        &app,
        json_request(
            "PUT",
            schedule_uri,
            &editor_token,
            json!({"revision": revision, "version": next_version, "publish_at": null}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {cleared}");
    assert!(cleared["publish_at"].is_null());
}

#[tokio::test]
async fn signed_preview_applies_the_issuers_field_read_policy() {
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
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(service, registry, gql, None, None, PathBuf::new(), false)
        .with_preview(crate::preview_token::PreviewConfig::from_env());
    let app = auth_router(state, false);

    // A custom role that can read articles but must never see `priority`.
    repo.upsert_role(storage::RoleDefinition {
        slug: "limited".to_string(),
        name: "Limited".to_string(),
        description: "Reads articles without the internal priority field.".to_string(),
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
        role_slug: "limited".to_string(),
        record_type: "articles".to_string(),
        create_scope: storage::AccessScope::None,
        read_scope: storage::AccessScope::All,
        update_scope: storage::AccessScope::None,
        delete_scope: storage::AccessScope::None,
        publish_scope: storage::AccessScope::None,
        approve_scope: storage::AccessScope::None,
        request_review_scope: storage::AccessScope::None,
        field_rules,
    })
    .await
    .unwrap();

    for (id, role) in [
        ("u-editor", Role::Editor),
        ("u-limited", Role::Custom("limited".into())),
    ] {
        repo.create_user(&User {
            email: None,
            id: id.into(),
            username: id.into(),
            password_hash: "hash".into(),
            role,
            active: true,
            created_at: "0".into(),
            updated_at: "0".into(),
        })
        .await
        .unwrap();
    }
    let (_, editor_tok) =
        auth::create_user_api_token(repo.as_ref(), "u-editor", "editor", None, None)
            .await
            .unwrap();
    let (_, limited_tok) =
        auth::create_user_api_token(repo.as_ref(), "u-limited", "limited", None, None)
            .await
            .unwrap();

    let (status, _, created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"Plan","priority":"internal-only-42"}}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap();

    // The limited role mints a token for the draft it is allowed to read.
    let (status, _, minted) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri(format!("/api/v1/content/articles/{id}/preview-token"))
            .header(header::AUTHORIZATION, format!("Bearer {limited_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {minted}");
    let preview_url = minted["preview_api_url"].as_str().unwrap().to_string();

    // Redeeming it without credentials must not reveal the hidden field.
    let (status, _, preview) = send_json(
        &app,
        Request::builder()
            .uri(preview_url)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {preview}");
    assert_eq!(preview["data"]["title"], "Plan");
    assert!(preview["data"].get("priority").is_none(), "body: {preview}");
    assert!(!preview.to_string().contains("internal-only-42"));
}

#[tokio::test]
async fn expanded_etag_changes_when_only_a_related_record_changes() {
    let yaml = r#"
collections:
  authors:
    name: Authors
    singular_name: Author
    fields:
      name: { type: text, required: true }
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: { type: text, required: true }
      author: { type: relation, to: authors }
"#;
    let registry: Registry = serde_saphyr::from_str(yaml).unwrap();
    let repo: Arc<dyn Repository> =
        Arc::from(storage::create_repository(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::new(registry.clone()),
        Arc::clone(&repo),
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
        std::path::PathBuf::from("themes/default/templates/record.html"),
        false,
    );
    let app = auth_router(state, false);
    repo.create_user(&User {
        email: None,
        id: "u-editor".into(),
        username: "editor".into(),
        password_hash: "hash".into(),
        role: Role::Editor,
        active: true,
        created_at: "0".into(),
        updated_at: "0".into(),
    })
    .await
    .unwrap();
    let (_, token) = auth::create_user_api_token(repo.as_ref(), "u-editor", "editor", None, None)
        .await
        .unwrap();

    let (_, _, author) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/authors")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{"name":"Ada"},"publish":true}"#))
            .unwrap(),
    )
    .await;
    let author_id = author["id"].as_str().unwrap().to_string();
    let (_, _, article) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(format!(
                r#"{{"data":{{"title":"Cached","author":"{author_id}"}},"publish":true}}"#
            )))
            .unwrap(),
    )
    .await;
    let article_id = article["id"].as_str().unwrap().to_string();
    let uri = format!("/api/v1/content/articles/{article_id}?expand=author");

    let (status, headers, first) = send_json(
        &app,
        Request::builder().uri(&uri).body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first["_expanded"]["author"]["data"]["name"], "Ada");
    let etag = headers[header::ETAG].to_str().unwrap().to_string();

    // Only the related author changes. The article's revision stays the same.
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/content/authors/{author_id}"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{"name":"Grace"},"publish":true}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // The stale tag must not return 304 with the old name.
    let (status, _, fresh) = send_json(
        &app,
        Request::builder()
            .uri(&uri)
            .header(header::IF_NONE_MATCH, etag.as_str())
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {fresh}");
    assert_eq!(fresh["_expanded"]["author"]["data"]["name"], "Grace");
}

#[tokio::test]
async fn responses_carry_revision_and_status_and_the_revision_chains_writes() {
    let registry = Arc::new(
        Registry::from_yaml(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text}\n",
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(service, registry, gql, None, None, PathBuf::new(), false);
    let app = auth_router(state, false);
    repo.create_user(&User {
        email: None,
        id: "u-editor".into(),
        username: "editor".into(),
        password_hash: "hash".into(),
        role: Role::Editor,
        active: true,
        created_at: "0".into(),
        updated_at: "0".into(),
    })
    .await
    .unwrap();
    let (_, token) = auth::create_user_api_token(repo.as_ref(), "u-editor", "editor", None, None)
        .await
        .unwrap();

    // Create: the response carries the revision and the draft status.
    let (status, _, created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{"title":"One"}}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_string();
    let revision = created["revision"]
        .as_i64()
        .expect("create returns a revision");
    assert_eq!(created["status"], "draft");

    // Update with the revision from the previous response: accepted, and the new revision is returned.
    let uri = format!("/api/v1/content/articles/{id}");
    let (status, _, updated) = send_json(
        &app,
        Request::builder()
            .method("PUT")
            .uri(&uri)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(format!(
                r#"{{"data":{{"title":"Two"}},"expected_revision":{revision}}}"#
            )))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {updated}");
    let next = updated["revision"].as_i64().unwrap();
    assert!(next > revision);

    // Reusing the stale revision conflicts.
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("PUT")
            .uri(&uri)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(format!(
                r#"{{"data":{{"title":"Three"}},"expected_revision":{revision}}}"#
            )))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Status follows publication: published, then changed by a newer draft.
    let record_id = id.clone();
    repo.publish(&record_id).await.unwrap();
    let (status, _, got) = send_json(
        &app,
        Request::builder()
            .uri(format!("{uri}?draft=true"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {got}");
    assert_eq!(got["status"], "published");
    assert_eq!(got["revision"].as_i64(), Some(next));
    let (status, _, changed) = send_json(
        &app,
        Request::builder()
            .method("PUT")
            .uri(&uri)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(format!(
                r#"{{"data":{{"title":"Four"}},"expected_revision":{next}}}"#
            )))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {changed}");
    assert_eq!(changed["status"], "changed");

    // A public read keeps the revision but does not say whether a newer draft exists.
    repo.publish(&record_id).await.unwrap();
    let (status, _, public) = send_json(
        &app,
        Request::builder().uri(&uri).body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {public}");
    assert!(
        public.get("status").is_none(),
        "public response has no status: {public}"
    );
    assert!(public["revision"].as_i64().is_some());
}

#[tokio::test]
async fn if_match_is_exact_and_must_agree_with_the_body() {
    let registry = Arc::new(
        Registry::from_yaml(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text}\n",
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(service, registry, gql, None, None, PathBuf::new(), false);
    let app = auth_router(state, false);
    repo.create_user(&User {
        email: None,
        id: "u-editor".into(),
        username: "editor".into(),
        password_hash: "hash".into(),
        role: Role::Editor,
        active: true,
        created_at: "0".into(),
        updated_at: "0".into(),
    })
    .await
    .unwrap();
    let (_, token) = auth::create_user_api_token(repo.as_ref(), "u-editor", "editor", None, None)
        .await
        .unwrap();
    let (_, _, created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{"title":"One"}}"#))
            .unwrap(),
    )
    .await;
    let id = created["id"].as_str().unwrap().to_string();
    let uri = format!("/api/v1/content/articles/{id}");
    let put = |if_match: Option<&str>, body: &str| {
        let mut builder = Request::builder()
            .method("PUT")
            .uri(&uri)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(value) = if_match {
            builder = builder.header(header::IF_MATCH, value);
        }
        builder.body(Body::from(body.to_string())).unwrap()
    };

    // A malformed precondition is refused, not ignored.
    let (status, _, _) = send_json(
        &app,
        put(Some("revision-one"), r#"{"data":{"title":"Two"}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // A precondition that disagrees with the body is refused.
    let (status, _, _) = send_json(
        &app,
        put(
            Some("\"99\""),
            r#"{"data":{"title":"Two"},"expected_revision":1}"#,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // A stale but well-formed precondition conflicts, and the draft is untouched.
    let (status, _, _) = send_json(&app, put(Some("\"99\""), r#"{"data":{"title":"Two"}}"#)).await;
    assert_eq!(status, StatusCode::CONFLICT);

    // `*` asks for no check and succeeds.
    let (status, _, _) = send_json(&app, put(Some("*"), r#"{"data":{"title":"Two"}}"#)).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn graphql_translation_mutations_apply_the_record_policy() {
    let (app, repo, admin_token, _editor_token, _viewer_token) = setup().await;
    let (status, _, created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{"title":"Admin draft"}}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_string();

    repo.upsert_role(storage::RoleDefinition {
        slug: "copywriter".to_string(),
        name: "Copywriter".to_string(),
        description: "Own articles only.".to_string(),
        is_system: false,
        is_admin: false,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    repo.upsert_role_permission(storage::RolePermission {
        role_slug: "copywriter".to_string(),
        record_type: "articles".to_string(),
        create_scope: storage::AccessScope::Own,
        read_scope: storage::AccessScope::Own,
        update_scope: storage::AccessScope::Own,
        delete_scope: storage::AccessScope::Own,
        publish_scope: storage::AccessScope::Own,
        approve_scope: storage::AccessScope::None,
        request_review_scope: storage::AccessScope::None,
        field_rules: std::collections::BTreeMap::new(),
    })
    .await
    .unwrap();
    repo.create_user(&User {
        email: None,
        id: "u-gql-copy".to_string(),
        username: "gql_copy".to_string(),
        password_hash: "unused".to_string(),
        role: Role::Custom("copywriter".to_string()),
        active: true,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    let (_, copy_token) =
        auth::create_user_api_token(repo.as_ref(), "u-gql-copy", "gql", None, None)
            .await
            .unwrap();

    // The article belongs to the admin, so a copywriter with own-only delete is refused.
    let query =
        format!(r#"{{"query":"mutation {{ deleteTranslation(id: \"{id}\", locale: \"pt\") }}"}}"#);
    let (status, _, response) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/graphql")
            .header(header::AUTHORIZATION, format!("Bearer {copy_token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(query))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let message = response["errors"][0]["message"]
        .as_str()
        .unwrap_or_default();
    assert!(message.contains("may only"), "{response}");
}

#[tokio::test]
async fn hidden_from_public_fields_stay_out_of_public_reads_and_search() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text}
      internal_notes: {type: text, searchable: true}
    permissions:
      hidden_from_public: [internal_notes]
"#,
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let article = service
        .create_draft(
            "articles",
            serde_json::json!({"title": "Public title", "internal_notes": "margin-secret"}),
        )
        .await
        .unwrap();
    assert!(service.publish(&article.id).await.unwrap());

    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        Arc::clone(&registry),
        gql,
        None,
        None,
        PathBuf::new(),
        false,
    );
    let app = auth_router(state, false);
    let (status, _, body) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/articles/{}", article.id))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["data"]["title"], "Public title");
    assert!(body["data"].get("internal_notes").is_none(), "{body}");
    assert!(!body.to_string().contains("margin-secret"));

    let hits = service
        .search(
            "margin",
            None,
            None,
            storage::SearchScope::Published,
            false,
            10,
        )
        .await
        .unwrap();
    assert!(hits.is_empty(), "published search leaked a hidden field");
    let drafts = service
        .search("margin", None, None, storage::SearchScope::Draft, false, 10)
        .await
        .unwrap();
    assert_eq!(drafts.len(), 1, "editors still find their own notes");
}

/// One hidden value, read through every anonymous HTTP and GraphQL surface. Each block names
/// the surface; a new public surface needs its own block here.
#[tokio::test]
async fn hidden_value_stays_out_of_every_anonymous_http_and_graphql_surface() {
    const SECRET: &str = "api-matrix-secret";
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
      slug: {type: slug, uses: title}
      internal_notes: {type: text, searchable: true}
    permissions:
      hidden_from_public: [internal_notes]
"#,
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let article = service
        .create_draft(
            "articles",
            serde_json::json!({
                "title": "Matrix Title",
                "slug": "matrix-title",
                "internal_notes": SECRET
            }),
        )
        .await
        .unwrap();
    assert!(service.publish(&article.id).await.unwrap());

    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        Arc::clone(&registry),
        gql.clone(),
        None,
        None,
        PathBuf::new(),
        false,
    );
    let app = auth_router(state, false);

    let mut bodies = Vec::new();
    // REST: by id, by slug, list, and the Markdown view of the slug.
    for uri in [
        format!("/api/v1/content/articles/{}", article.id),
        "/api/v1/content/articles/by-slug/matrix-title".to_string(),
        "/api/v1/content/articles".to_string(),
    ] {
        let (status, _, body) = send_json(
            &app,
            Request::builder().uri(&uri).body(Body::empty()).unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
        bodies.push((uri, body.to_string()));
    }
    let markdown = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/content/articles/by-slug/matrix-title")
                .header(header::ACCEPT, "text/markdown")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let markdown = String::from_utf8(
        axum::body::to_bytes(markdown.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    bodies.push(("markdown by slug".into(), markdown));

    // llms.txt and llms-full.txt.
    for uri in ["/llms.txt", "/llms-full.txt"] {
        let response = app
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{uri}");
        let text = String::from_utf8(
            axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
        .unwrap();
        bodies.push((uri.into(), text));
    }

    // GraphQL list.
    let response = gql
        .execute("{ listDocuments(type: \"articles\") { id data } }")
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    bodies.push(("graphql list".into(), response.data.to_string()));

    // GraphQL single record by id and by slug. Each must answer with the record, so the
    // check below cannot pass on an empty reply.
    let response = gql
        .execute(&format!(
            "{{ getDocument(id: \"{}\") {{ id data }} }}",
            article.id
        ))
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    assert!(
        !response.data.to_string().contains("null"),
        "{}",
        response.data
    );
    bodies.push(("graphql by id".into(), response.data.to_string()));
    let response = gql
        .execute("{ getDocumentBySlug(type: \"articles\", slug: \"matrix-title\") { id data } }")
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    assert!(
        !response.data.to_string().contains("null"),
        "{}",
        response.data
    );
    bodies.push(("graphql by slug".into(), response.data.to_string()));

    for (surface, text) in &bodies {
        assert!(
            !text.contains(SECRET),
            "{surface} leaked the hidden value: {text}"
        );
    }

    // Search over published content must not match the hidden value; drafts still do.
    let (status, _, body) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/search?q={SECRET}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The response echoes the query, so check the results only.
    assert_eq!(body["results"].as_array().map(Vec::len), Some(0), "{body}");
}

#[tokio::test]
async fn hidden_value_stays_out_of_public_expansions() {
    const SECRET: &str = "expand-secret";
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  authors:
    name: Authors
    singular_name: Author
    fields:
      name: {type: text, required: true}
      private_note: {type: text}
    permissions:
      hidden_from_public: [private_note]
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
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let author = service
        .create_draft(
            "authors",
            serde_json::json!({"name": "Ada", "private_note": SECRET}),
        )
        .await
        .unwrap();
    assert!(service.publish(&author.id).await.unwrap());
    let article = service
        .create_draft(
            "articles",
            serde_json::json!({"title": "Expanded", "author": author.id}),
        )
        .await
        .unwrap();
    assert!(service.publish(&article.id).await.unwrap());

    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        Arc::clone(&registry),
        gql,
        None,
        None,
        PathBuf::new(),
        false,
    );
    let app = auth_router(state, false);
    let (status, _, body) = send_json(
        &app,
        Request::builder()
            .uri(format!(
                "/api/v1/content/articles/{}?expand=author",
                article.id
            ))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["_expanded"]["author"]["data"]["name"], "Ada", "{body}");
    assert!(
        !body.to_string().contains(SECRET),
        "expansion leaked: {body}"
    );
}

#[tokio::test]
async fn hidden_value_stays_out_of_public_html() {
    const SECRET: &str = "html-secret";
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
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let article = service
        .create_draft(
            "articles",
            serde_json::json!({"title": "Page", "internal_notes": SECRET}),
        )
        .await
        .unwrap();
    assert!(service.publish(&article.id).await.unwrap());
    let template =
        std::env::temp_dir().join(format!("seder-html-matrix-{}.html", std::process::id()));
    std::fs::write(
        &template,
        "{{ record.data.title }}|{{ record.data.internal_notes }}",
    )
    .unwrap();

    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        Arc::clone(&registry),
        gql,
        None,
        None,
        template.clone(),
        false,
    );
    let app = auth_router(state, false);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/articles/{}", article.id))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let html = String::from_utf8(
        axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    let _ = std::fs::remove_file(&template);
    assert_eq!(status, StatusCode::OK, "{html}");
    assert!(html.contains("Page"), "{html}");
    assert!(!html.contains(SECRET), "public HTML leaked: {html}");
}

#[tokio::test]
async fn rest_update_keeps_fields_the_client_omits() {
    let (app, _repo, admin_token, _editor_token, _viewer_token) = setup().await;
    let (status, _, created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{"title":"First","priority":5}}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_string();

    let (status, _, updated) = send_json(
        &app,
        Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/content/articles/{id}"))
            .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{"title":"Second"}}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {updated}");
    assert_eq!(updated["data"]["title"], "Second");
    assert_eq!(updated["data"]["priority"], 5, "{updated}");

    let (status, _, cleared) = send_json(
        &app,
        Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/content/articles/{id}"))
            .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{"priority":null}}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {cleared}");
    assert!(cleared["data"]["priority"].is_null(), "{cleared}");
    assert_eq!(cleared["data"]["title"], "Second", "{cleared}");
}

#[tokio::test]
async fn hidden_from_public_singletons_are_stripped_on_rest_and_graphql() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
singletons:
  site_settings:
    name: Site settings
    singular_name: Site settings
    fields:
      site_name: {type: text}
      contact_margin: {type: text}
    permissions:
      hidden_from_public: [contact_margin]
"#,
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let settings = service
        .create_draft(
            "site_settings",
            serde_json::json!({"site_name": "Seder", "contact_margin": "margin-secret"}),
        )
        .await
        .unwrap();
    assert!(service.publish(&settings.id).await.unwrap());

    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        Arc::clone(&registry),
        gql,
        None,
        None,
        PathBuf::new(),
        false,
    );
    let app = auth_router(state, false);
    let (status, _, body) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/singletons/site_settings")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    assert_eq!(body["data"]["site_name"], "Seder");
    assert!(!body.to_string().contains("margin-secret"), "{body}");

    let (status, _, response) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/graphql")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"query":"{ getSingleton(type: \"site_settings\") { data } }"}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !response.to_string().contains("margin-secret"),
        "{response}"
    );
}

/// A custom role with no grants at all must be refused on every content route for a record
/// that exists, and must never see the record's data in a refusal body.
#[tokio::test]
async fn deny_all_role_is_refused_on_every_rest_content_route() {
    let (app, repo, admin_token, _editor, _viewer) = setup().await;
    let (status, _, created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{"title":"Secret Title"}}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_string();
    // Left as a draft: the outsider must not see it through any public or draft route.

    repo.upsert_role(storage::RoleDefinition {
        slug: "outsider".to_string(),
        name: "Outsider".to_string(),
        description: "No grants at all.".to_string(),
        is_system: false,
        is_admin: false,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    repo.create_user(&User {
        email: None,
        id: "u-outsider".to_string(),
        username: "outsider".to_string(),
        password_hash: "unused".to_string(),
        role: Role::Custom("outsider".to_string()),
        active: true,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    let (_, raw) = auth::create_user_api_token(repo.as_ref(), "u-outsider", "rest", None, None)
        .await
        .unwrap();

    let failures = refused_on_gated_routes(&app, &raw, &id, false, false).await;
    assert!(
        failures.is_empty(),
        "deny-all role reached:\n{}",
        failures.join("\n")
    );
}

/// Every content route for one article, with a body that is valid where the route parses one.
fn gated_content_routes(id: &str) -> Vec<(&'static str, String, Body)> {
    let base = format!("/api/v1/content/articles/{id}");
    let json_body = |data: &str| Body::from(format!(r#"{{"data":{data}}}"#));
    vec![
        (
            "GET",
            "/api/v1/content/articles?draft=true".into(),
            Body::empty(),
        ),
        (
            "POST",
            "/api/v1/content/articles".into(),
            json_body(r#"{"title":"Injected"}"#),
        ),
        (
            "GET",
            "/api/v1/content/articles/by-slug/secret-title".into(),
            Body::empty(),
        ),
        ("GET", format!("{base}?draft=true"), Body::empty()),
        ("PUT", base.clone(), json_body(r#"{"title":"Injected"}"#)),
        ("DELETE", base.clone(), Body::empty()),
        ("POST", format!("{base}/publish"), Body::empty()),
        ("GET", format!("{base}/schedule"), Body::empty()),
        (
            "PUT",
            format!("{base}/schedule"),
            Body::from(r#"{"revision":1,"version":0,"publish_at":"2030-01-01T00:00:00Z"}"#),
        ),
        ("POST", format!("{base}/review/request"), Body::empty()),
        ("POST", format!("{base}/review/approve"), Body::from("{}")),
        ("POST", format!("{base}/review/reject"), Body::from("{}")),
        ("POST", format!("{base}/unpublish"), Body::empty()),
        (
            "PUT",
            format!("{base}/translations/fr"),
            json_body(r#"{"title":"Injected"}"#),
        ),
        ("DELETE", format!("{base}/translations/fr"), Body::empty()),
        (
            "POST",
            format!("{base}/translations/fr/publish"),
            Body::empty(),
        ),
        (
            "POST",
            format!("{base}/translations/fr/unpublish"),
            Body::empty(),
        ),
        ("GET", format!("{base}/revisions"), Body::empty()),
        ("POST", format!("{base}/revisions/1/restore"), Body::empty()),
        ("POST", format!("{base}/preview-token"), Body::from("{}")),
    ]
}

/// Sends each gated route with `raw` and returns what the caller should not have seen: a
/// status other than 403 on a gated route, or the draft's title in any response. The listing
/// and slug lookup are public reads, so they may answer 200 or 404 with no title.
///
/// `published` says the record is public, so the public listing and slug lookup may show it.
/// `own_create` says the role may create its own records, so the create route may succeed.
async fn refused_on_gated_routes(
    app: &Router,
    raw: &str,
    id: &str,
    published: bool,
    own_create: bool,
) -> Vec<String> {
    let public_reads = ["GET /api/v1/content/articles/by-slug/secret-title"];
    let mut failures = Vec::new();
    for (method, uri, body) in gated_content_routes(id) {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(&uri)
                    .header(header::AUTHORIZATION, format!("Bearer {raw}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(body)
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let public_read = public_reads.contains(&format!("{method} {uri}").as_str());
        let own_draft_list =
            own_create && method == "GET" && uri == "/api/v1/content/articles?draft=true";
        let leaked =
            String::from_utf8_lossy(&bytes).contains("Secret Title") && !(public_read && published);
        let expected_ok = if public_read {
            status.is_success() || status == StatusCode::NOT_FOUND
        } else if own_draft_list {
            status == StatusCode::OK
        } else if own_create && method == "POST" && uri == "/api/v1/content/articles" {
            status == StatusCode::CREATED
        } else {
            status == StatusCode::FORBIDDEN
        };
        if !expected_ok || leaked {
            failures.push(format!("{method} {uri} -> {status} leaked={leaked}"));
        }
    }
    failures
}

/// An own-only role may act on its own drafts, and every other user of the same role is
/// refused on every gated route for them.
#[tokio::test]
async fn own_only_role_is_refused_on_other_users_records_on_every_rest_route() {
    let (app, repo, _admin, _editor, _viewer) = setup().await;
    repo.upsert_role(storage::RoleDefinition {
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
    repo.upsert_role_permission(storage::RolePermission {
        role_slug: "copywriter".to_string(),
        record_type: "articles".to_string(),
        create_scope: storage::AccessScope::Own,
        read_scope: storage::AccessScope::Own,
        update_scope: storage::AccessScope::Own,
        delete_scope: storage::AccessScope::Own,
        publish_scope: storage::AccessScope::Own,
        approve_scope: storage::AccessScope::None,
        request_review_scope: storage::AccessScope::None,
        field_rules: Default::default(),
    })
    .await
    .unwrap();
    let mut tokens = Vec::new();
    for (id, username) in [("u-alice", "alice"), ("u-bob", "bob")] {
        repo.create_user(&User {
            email: None,
            id: id.to_string(),
            username: username.to_string(),
            password_hash: "unused".to_string(),
            role: Role::Custom("copywriter".to_string()),
            active: true,
            created_at: "1".to_string(),
            updated_at: "1".to_string(),
        })
        .await
        .unwrap();
        let (_, raw) = auth::create_user_api_token(repo.as_ref(), id, "rest", None, None)
            .await
            .unwrap();
        tokens.push(raw);
    }
    let (alice, bob) = (&tokens[0], &tokens[1]);

    let (status, _, created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {alice}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{"title":"Secret Title"}}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_string();

    // Alice is not blocked by her own role: she can read and publish her draft.
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/articles/{id}?draft=true"))
            .header(header::AUTHORIZATION, format!("Bearer {alice}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri(format!("/api/v1/content/articles/{id}/publish"))
            .header(header::AUTHORIZATION, format!("Bearer {alice}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Bob, same role, is refused on every gated route for Alice's record. Its title may show
    // on the public listing and slug lookup because it is published; he may create his own.
    let failures = refused_on_gated_routes(&app, bob, &id, true, true).await;
    assert!(
        failures.is_empty(),
        "own-only role reached another user's record:\n{}",
        failures.join("\n")
    );
}

/// Every REST route must be declared here as covered by a role matrix or as outside the
/// matrix on purpose. A new route without a line fails this test.
#[test]
fn every_rest_route_is_covered_by_a_matrix_or_excluded_on_purpose() {
    // Covered by `deny_all_role_is_refused_on_every_rest_content_route`,
    // `own_only_role_is_refused_on_other_users_records_on_every_rest_route`.
    const MATRIX_COVERED: &[&str] = &[
        "/content/{record_type}",
        "/content/{record_type}/by-slug/{slug}",
        "/content/{record_type}/{id}",
        "/content/{record_type}/{id}/publish",
        "/content/{record_type}/{id}/schedule",
        "/content/{record_type}/{id}/review/request",
        "/content/{record_type}/{id}/review/approve",
        "/content/{record_type}/{id}/review/reject",
        "/content/{record_type}/{id}/unpublish",
        "/content/{record_type}/{id}/translations/{locale}",
        "/content/{record_type}/{id}/translations/{locale}/publish",
        "/content/{record_type}/{id}/translations/{locale}/unpublish",
        "/content/{record_type}/{id}/revisions",
        "/content/{record_type}/{id}/revisions/{revision}/restore",
        "/content/{record_type}/{id}/preview-token",
    ];
    // Public or unauthenticated by design, or authorised by a different rule.
    const EXCLUDED: &[&str] = &[
        "/preview/{token}",
        "/singletons/{record_type}",
        "/search",
        "/search/suggest",
        "/openapi.json",
        "/schema.json",
        "/manifest",
        "/redirects",
        "/forms/{form_key}",
        "/forms/{form_key}/submissions",
        "/audit",
    ];
    let source = include_str!("../rest.rs");
    let declared: std::collections::BTreeSet<String> = source
        .split(".route(")
        .skip(1)
        .filter_map(|chunk| {
            let start = chunk.find('"')? + 1;
            let end = start + chunk[start..].find('"')?;
            Some(chunk[start..end].to_string())
        })
        .collect();
    let known: std::collections::BTreeSet<String> = MATRIX_COVERED
        .iter()
        .chain(EXCLUDED.iter())
        .map(|route| route.to_string())
        .collect();
    let unlisted: Vec<&String> = declared.difference(&known).collect();
    let stale: Vec<&String> = known.difference(&declared).collect();
    assert!(
        unlisted.is_empty(),
        "routes with no matrix entry: {unlisted:?}"
    );
    assert!(
        stale.is_empty(),
        "matrix lists routes that no longer exist: {stale:?}"
    );
}

/// Public queries cannot match, order or filter by a relation held in a hidden field, over
/// REST or GraphQL. A visible relation to the same target still matches.
#[tokio::test]
async fn public_references_predicates_and_sorts_ignore_hidden_relations() {
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
taxonomies:
  topics:
    name: Topics
    singular_name: Topic
    fields:
      name: {type: text, required: true}
collections:
  articles:
    name: Articles
    singular_name: Article
    permissions:
      hidden_from_public: [topic]
    fields:
      title: {type: text, required: true}
      topic: {type: relation, to: topics}
      section: {type: relation, to: topics}
"#,
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let mut topic_ids = Vec::new();
    for name in ["Alpha", "Beta"] {
        let topic = service
            .create_draft("topics", json!({"name": name}))
            .await
            .unwrap();
        assert!(service.publish(&topic.id).await.unwrap());
        topic_ids.push(topic.id);
    }
    let (alpha, beta) = (topic_ids[0].clone(), topic_ids[1].clone());
    // A: hidden topic Alpha, visible section Beta. B: hidden topic Beta, visible section Alpha.
    for (title, topic, section) in [("First", &alpha, &beta), ("Second", &beta, &alpha)] {
        let article = service
            .create_draft(
                "articles",
                json!({"title": title, "topic": topic, "section": section}),
            )
            .await
            .unwrap();
        assert!(service.publish(&article.id).await.unwrap());
    }

    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let gql_exec = gql.clone();
    let state = AppState::new(
        Arc::clone(&service),
        Arc::clone(&registry),
        gql,
        None,
        None,
        PathBuf::new(),
        false,
    );
    let app = auth_router(state, false);
    let titles = |body: &Value| -> Vec<String> {
        let mut titles: Vec<String> = body["items"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .filter_map(|item| item["data"]["title"].as_str().map(str::to_string))
            .collect();
        titles.sort();
        titles
    };
    let get = |uri: String| {
        let app = app.clone();
        async move {
            let (status, _, body) = send_json(
                &app,
                Request::builder().uri(uri).body(Body::empty()).unwrap(),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "body: {body}");
            body
        }
    };
    let enc = |raw: &str| -> String {
        raw.bytes()
            .map(|b| match b {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect()
    };
    let gql_titles = |query: String| {
        let gql_exec = gql_exec.clone();
        async move {
            let response = gql_exec.execute(async_graphql::Request::new(query)).await;
            assert!(response.errors.is_empty(), "{:?}", response.errors);
            let data = response.data.into_json().unwrap();
            let mut titles: Vec<String> = data["listDocuments"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|item| item["data"]["title"].as_str().map(str::to_string))
                .collect();
            titles.sort();
            titles
        }
    };

    // The visible section matches; the hidden topic must not.
    let by_section = get(format!("/api/v1/content/articles?references_id={beta}")).await;
    assert_eq!(titles(&by_section), vec!["First".to_string()]);
    let by_hidden = get(format!("/api/v1/content/articles?references_id={alpha}")).await;
    assert_eq!(titles(&by_hidden), vec!["Second".to_string()]);

    // A predicate on the hidden relation matches nothing.
    let predicate = enc(&format!(
        r#"[{{"field":"topic","operator":"eq","value":"{alpha}"}}]"#
    ));
    let by_predicate = get(format!("/api/v1/content/articles?predicates={predicate}")).await;
    assert!(titles(&by_predicate).is_empty(), "{by_predicate}");

    // Sorting on the hidden relation gives the unsorted order.
    let unsorted = get("/api/v1/content/articles?limit=10".to_string()).await;
    let sorted = get("/api/v1/content/articles?limit=10&sort=topic".to_string()).await;
    let ids = |body: &Value| -> Vec<String> {
        body["items"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .filter_map(|item| item["id"].as_str().map(str::to_string))
            .collect()
    };
    assert_eq!(
        ids(&sorted),
        ids(&unsorted),
        "sorting on a hidden relation reordered the list"
    );

    // GraphQL applies the same rule to references.
    let by_section = gql_titles(format!(
        r#"{{ listDocuments(type: "articles", options: {{referencesId: "{beta}"}}) {{ data }} }}"#
    ))
    .await;
    assert_eq!(by_section, vec!["First".to_string()]);
    let by_hidden = gql_titles(format!(
        r#"{{ listDocuments(type: "articles", options: {{referencesId: "{alpha}"}}) {{ data }} }}"#
    ))
    .await;
    assert_eq!(by_hidden, vec!["Second".to_string()]);
}

/// `meta.has_next` tells a client whether another page exists, without a count query.
#[tokio::test]
async fn list_pages_report_has_next_at_the_last_page() {
    let yaml = "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text, required: true}\n";
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    for title in ["One", "Two", "Three"] {
        let draft = service
            .create_draft("articles", json!({"title": title}))
            .await
            .unwrap();
        service.publish_snapshot(&draft).await.unwrap();
    }
    let graphql = crate::build_schema(Arc::clone(&registry), Arc::clone(&service));
    let state = crate::admin::AppState::new(
        service,
        registry,
        graphql,
        None,
        None,
        std::path::PathBuf::from("themes/default/templates/record.html"),
        false,
    );
    let runtime = Arc::new(crate::admin::settings::Runtime::new(state.clone(), None));
    let app = crate::admin::router(state, runtime, false);

    let (status, _, first) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/articles?limit=2&offset=0")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first["items"].as_array().unwrap().len(), 2);
    assert_eq!(first["meta"]["has_next"], true);

    let (_, _, last) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/articles?limit=2&offset=2")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(last["items"].as_array().unwrap().len(), 1);
    assert_eq!(last["meta"]["has_next"], false);
    assert!(last["meta"].get("total").is_none(), "only on request");

    // ADR 0100: the total ignores limit and offset, also past the last page.
    for query in ["limit=2&total=true", "limit=2&offset=50&total=true"] {
        let (status, _, page) = send_json(
            &app,
            Request::builder()
                .uri(format!("/api/v1/content/articles?{query}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(page["meta"]["total"], 3, "{query}");
    }
}

/// A role that may read every draft but has no right to a hidden field gets no value of that
/// field over REST. The administrator control reads the same draft and sees the value.
#[tokio::test]
async fn hidden_field_value_stays_out_of_rest_drafts_for_a_role_without_the_field() {
    let (app, repo, admin_token, _editor_token, _viewer_token) = setup().await;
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
        update_scope: storage::AccessScope::None,
        delete_scope: storage::AccessScope::None,
        publish_scope: storage::AccessScope::None,
        approve_scope: storage::AccessScope::None,
        request_review_scope: storage::AccessScope::None,
        field_rules,
    })
    .await
    .unwrap();
    repo.create_user(&User {
        email: None,
        id: "u-reader".to_string(),
        username: "reader".to_string(),
        password_hash: "unused".to_string(),
        role: Role::Custom("reader".to_string()),
        active: true,
        created_at: "1".to_string(),
        updated_at: "1".to_string(),
    })
    .await
    .unwrap();
    let (_, reader_token) =
        auth::create_user_api_token(repo.as_ref(), "u-reader", "rest", None, None)
            .await
            .unwrap();

    const SECRET: i64 = 7731;
    let (status, _, created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(format!(
                r#"{{"data":{{"title":"Visible","priority":{SECRET}}}}}"#
            )))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap().to_string();
    let uri = format!("/api/v1/content/articles/{id}?draft=true");

    // Control: the administrator reads the draft and sees the value.
    let (status, _, admin_view) = send_json(
        &app,
        Request::builder()
            .uri(&uri)
            .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        admin_view["data"]["priority"], SECRET,
        "control missing the value"
    );

    let (status, _, reader_view) = send_json(
        &app,
        Request::builder()
            .uri(&uri)
            .header(header::AUTHORIZATION, format!("Bearer {reader_token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "reader refused on a draft it may read"
    );
    assert!(
        reader_view["data"].get("priority").is_none(),
        "hidden value reached the reader: {reader_view}"
    );
}

/// A page of the largest allowed size reports `has_next` when more records follow. The page
/// is fetched one row longer than requested, so the storage cap must allow that row.
#[tokio::test]
async fn list_at_the_maximum_page_size_reports_has_next() {
    let yaml = "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text, required: true}\n";
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    for index in 0..101 {
        let draft = service
            .create_draft("articles", json!({"title": format!("Article {index:03}")}))
            .await
            .unwrap();
        service.publish_snapshot(&draft).await.unwrap();
    }
    let graphql = crate::build_schema(Arc::clone(&registry), Arc::clone(&service));
    let state = crate::admin::AppState::new(
        service,
        registry,
        graphql,
        None,
        None,
        std::path::PathBuf::from("themes/default/templates/record.html"),
        false,
    );
    let runtime = Arc::new(crate::admin::settings::Runtime::new(state.clone(), None));
    let app = crate::admin::router(state, runtime, false);

    let (status, _, page) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/articles?limit=100&offset=0")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["items"].as_array().unwrap().len(), 100);
    assert_eq!(
        page["meta"]["has_next"], true,
        "101 records, first page of 100"
    );
}

#[tokio::test]
async fn expand_refuses_unknown_non_relation_and_too_deep_specs() {
    let registry = Arc::new(
        Registry::from_yaml(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text, required: true}\n",
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(service, registry, gql, None, None, PathBuf::new(), false);
    let app = auth_router(state, false);
    repo.create_user(&User {
        email: None,
        id: "u-editor".into(),
        username: "editor".into(),
        password_hash: "hash".into(),
        role: Role::Editor,
        active: true,
        created_at: "0".into(),
        updated_at: "0".into(),
    })
    .await
    .unwrap();
    let (_, token) = auth::create_user_api_token(repo.as_ref(), "u-editor", "editor", None, None)
        .await
        .unwrap();
    let (status, _, created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{"title":"One"},"publish":true}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");
    let id = created["id"].as_str().unwrap();

    for expand in ["nope", "title", "title.heading", "a.b.c", "a..b"] {
        let (status, _, body) = send_json(
            &app,
            Request::builder()
                .uri(format!("/api/v1/content/articles/{id}?expand={expand}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "expand={expand}: {body}");
        let (status, _, body) = send_json(
            &app,
            Request::builder()
                .uri(format!("/api/v1/content/articles?expand={expand}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "list expand={expand}: {body}"
        );
    }

    let (status, _, body) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/articles/{id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "no expand is accepted: {body}");
}

/// ADR 0103: a card is a reference like any other, and public output follows the publication
/// of the record behind it.
#[tokio::test]
async fn record_cards_expand_count_as_usage_and_follow_publication() {
    let registry = Arc::new(
        Registry::from_yaml(
            r"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
      body: {type: richtext, records: [starships]}
      notes: {type: richtext}
  starships:
    name: Starships
    singular_name: Starship
    fields:
      name: {type: text, required: true}
",
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        registry,
        gql,
        None,
        None,
        PathBuf::new(),
        false,
    );
    let app = auth_router(state, false);
    let ship = |name: &str| json!({ "name": name });
    let falcon = service
        .create_draft("starships", ship("Falcon <YT>"))
        .await
        .unwrap();
    let hidden = service
        .create_draft("starships", ship("Secret"))
        .await
        .unwrap();
    service.publish(&falcon.id).await.unwrap();
    let card = |id: &str| json!({"type": "record", "attrs": {"type": "starships", "id": id}});
    let body =
        json!({"type": "doc", "content": [card(&falcon.id), card(&hidden.id), card(&falcon.id)]});

    for refused in [
        json!({"title": "A", "notes": body}),
        json!({"title": "A", "body": {"type": "doc", "content": [card("missing")]}}),
    ] {
        assert!(service.create_draft("articles", refused).await.is_err());
    }
    let article = service
        .create_draft("articles", json!({"title": "Ships", "body": body}))
        .await
        .unwrap();
    service.publish(&article.id).await.unwrap();

    let read = |query: &str| {
        Request::builder()
            .uri(format!("/api/v1/content/articles{query}"))
            .body(Body::empty())
            .unwrap()
    };
    let (status, _, found) = send_json(&app, read(&format!("/{}?expand=body", article.id))).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(found["data"]["body"], body, "the document stays as stored");
    let expanded = found["_expanded"]["body"].as_array().unwrap();
    assert_eq!(expanded.len(), 1, "once, and only published: {found}");
    assert_eq!(expanded[0]["id"], falcon.id);
    assert_eq!(expanded[0]["data"]["name"], "Falcon <YT>");
    let (status, _, _) = send_json(&app, read(&format!("/{}?expand=body.name", article.id))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, _, used) = send_json(&app, read(&format!("?references_id={}", falcon.id))).await;
    assert_eq!(used["items"][0]["id"], article.id, "{used}");
    assert!(service.delete_draft(&falcon.id).await.is_err());

    let page = |template: &'static str| {
        let (service, article) = (Arc::clone(&service), article.id.clone());
        async move {
            let record = service.public_record(&article).await.unwrap().unwrap();
            service
                .render_composition(template, &record, application::RenderMode::Published)
                .await
                .unwrap()
        }
    };
    let html = page("{{ record.data.body | rich_text }}").await;
    assert_eq!(html.matches("Falcon &lt;YT&gt;</p>").count(), 2, "{html}");
    assert!(!html.contains("Secret"), "{html}");
    let markdown = |id: String| read(&format!("/{id}?format=markdown"));
    let response = app
        .clone()
        .oneshot(markdown(article.id.clone()))
        .await
        .unwrap();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(text.contains("**Falcon <YT>**"), "{text}");
    assert!(!text.contains("Secret"), "{text}");

    service.unpublish(&falcon.id).await.unwrap();
    let (_, _, found) = send_json(&app, read(&format!("/{}?expand=body", article.id))).await;
    assert_eq!(found["data"]["body"], body, "the card stays: {found}");
    assert_eq!(found["_expanded"]["body"], json!([]));
    assert_eq!(page("{{ record.data.body | rich_text }}").await, "");
}

#[tokio::test]
async fn menus_expand_to_the_finished_tree_of_one_language() {
    let registry = Arc::new(
        Registry::from_yaml(
            r"
locales: {default: en, supported: [en, de]}
singletons:
  main_menu:
    name: Main menu
    singular_name: Main menu
    fields:
      items: {type: menu, records: [pages], max_depth: 2}
collections:
  pages:
    name: Pages
    singular_name: Page
    fields:
      title: {type: text, required: true}
      slug: {type: slug, uses: title}
",
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        registry,
        gql,
        None,
        None,
        PathBuf::new(),
        false,
    );
    let app = auth_router(state, false);
    let mut pages = Vec::new();
    for index in 0..60 {
        let title = json!({ "title": format!("Page {index}") });
        let page = service.create_draft("pages", title).await.unwrap();
        service.publish(&page.id).await.unwrap();
        pages.push(page.id);
    }
    let link = |id: &str| json!({"record": {"type": "pages", "id": id}});

    for refused in [
        json!([link("missing")]),
        json!([{"label": "x", "url": "javascript:alert(1)"}]),
        json!([{"label": {"fr": "x"}, "url": "/"}]),
    ] {
        let menu = json!({ "items": refused });
        assert!(service.create_draft("main_menu", menu).await.is_err());
    }
    let mut items = vec![json!({
        "label": {"en": "Offer", "de": "Angebot"},
        "record": {"type": "pages", "id": pages[0]},
        "children": [{"label": "Nur hier", "url": "/de", "locales": {"only": ["de"]}}]
    })];
    items.extend(pages[1..].iter().map(|id| link(id)));
    let menu = service
        .create_draft("main_menu", json!({ "items": items }))
        .await
        .unwrap();
    service.publish(&menu.id).await.unwrap();

    let read = |path: String| {
        Request::builder()
            .uri(format!("/api/v1/singletons/{path}"))
            .body(Body::empty())
            .unwrap()
    };
    let german = || read("main_menu?expand=items&locale=de".to_string());
    let (status, headers, found) = send_json(&app, german()).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(
        found["data"]["items"],
        json!(items),
        "the value stays as stored"
    );
    let tree = found["_expanded"]["items"].as_array().unwrap();
    assert_eq!(tree.len(), 60, "a menu is not cut like a list of relations");
    assert_eq!(
        tree[0],
        json!({"kind": "record", "label": "Angebot",
            "record": {"type": "pages", "id": pages[0], "slug": "page-0"},
            "children": [{"kind": "url", "label": "Nur hier", "url": "/de", "children": []}]})
    );
    assert_eq!(tree[1]["label"], "Page 1");
    let (_, _, english) = send_json(&app, read("main_menu?expand=items".to_string())).await;
    assert_eq!(english["_expanded"]["items"][0]["label"], "Offer");
    assert_eq!(english["_expanded"]["items"][0]["children"], json!([]));
    let (status, _, _) = send_json(&app, read("main_menu?expand=items.title".to_string())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    assert!(service.delete_draft(&pages[0]).await.is_err());
    service.unpublish(&pages[0]).await.unwrap();
    service.unpublish(&pages[1]).await.unwrap();
    let (_, later, found) = send_json(&app, german()).await;
    assert_ne!(headers["etag"], later["etag"]);
    let tree = found["_expanded"]["items"].as_array().unwrap();
    assert_eq!(tree.len(), 59);
    assert_eq!(tree[0]["kind"], "heading", "it still has an item below");
    assert_eq!(tree[0]["label"], "Angebot");
    let (_, _, english) = send_json(&app, read("main_menu?expand=items".to_string())).await;
    assert_eq!(english["_expanded"]["items"][0]["label"], "Page 2");
}

#[tokio::test]
async fn list_bounds_are_identical_over_rest_and_graphql() {
    let registry = Arc::new(
        Registry::from_yaml(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text, required: true}\n",
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        Arc::clone(&registry),
        gql.clone(),
        None,
        None,
        PathBuf::new(),
        false,
    );
    let app = auth_router(state, false);
    repo.create_user(&User {
        email: None,
        id: "u-editor".into(),
        username: "editor".into(),
        password_hash: "hash".into(),
        role: Role::Editor,
        active: true,
        created_at: "0".into(),
        updated_at: "0".into(),
    })
    .await
    .unwrap();
    let (_, token) = auth::create_user_api_token(repo.as_ref(), "u-editor", "editor", None, None)
        .await
        .unwrap();
    let (status, _, created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{"title":"One"},"publish":true}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "body: {created}");

    for (limit, offset) in [("0", "0"), ("-1", "0"), ("101", "0"), ("10", "-1")] {
        let (status, _, body) = send_json(
            &app,
            Request::builder()
                .uri(format!(
                    "/api/v1/content/articles?limit={limit}&offset={offset}"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "REST limit={limit} offset={offset}: {body}"
        );
        let response = gql
            .execute(format!(
                r#"{{ listDocuments(type: "articles", options: {{limit: {limit}, offset: {offset}}}) {{ id }} }}"#
            ))
            .await;
        assert!(
            !response.errors.is_empty(),
            "GraphQL limit={limit} offset={offset} must be refused"
        );
    }

    let (status, _, body) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/articles?limit=100")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "body: {body}");
    let response = gql
        .execute(r#"{ listDocuments(type: "articles", options: {limit: 100}) { id } }"#)
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
}

#[tokio::test]
async fn search_pages_with_has_next_and_refuses_long_queries_and_bad_bounds() {
    let registry = Arc::new(
        Registry::from_yaml(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text, required: true}\n",
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(service, registry, gql, None, None, PathBuf::new(), false);
    let app = auth_router(state, false);
    repo.create_user(&User {
        email: None,
        id: "u-editor".into(),
        username: "editor".into(),
        password_hash: "hash".into(),
        role: Role::Editor,
        active: true,
        created_at: "0".into(),
        updated_at: "0".into(),
    })
    .await
    .unwrap();
    let (_, token) = auth::create_user_api_token(repo.as_ref(), "u-editor", "editor", None, None)
        .await
        .unwrap();
    for name in ["alpha", "bravo", "charlie", "delta", "echo"] {
        let (status, _, body) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri("/api/v1/content/articles")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"data":{{"title":"Harbour {name}"}},"publish":true}}"#
                )))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "body: {body}");
    }

    let get = |uri: String| {
        let app = app.clone();
        async move {
            send_json(
                &app,
                Request::builder().uri(uri).body(Body::empty()).unwrap(),
            )
            .await
        }
    };
    let mut seen = Vec::new();
    for (offset, expect_more) in [(0, true), (2, true), (4, false)] {
        let (status, _, body) =
            get(format!("/api/v1/search?q=harbour&limit=2&offset={offset}")).await;
        assert_eq!(status, StatusCode::OK, "body: {body}");
        assert_eq!(
            body["meta"]["has_next"], expect_more,
            "offset {offset}: {body}"
        );
        seen.extend(
            body["results"]
                .as_array()
                .unwrap()
                .iter()
                .map(|hit| hit["id"].as_str().unwrap().to_string()),
        );
    }
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 5, "pages cover every hit once");

    let thirteen = (1..=13)
        .map(|n| format!("term{n}"))
        .collect::<Vec<_>>()
        .join("+");
    for uri in [
        format!("/api/v1/search?q={thirteen}"),
        "/api/v1/search?q=harbour&limit=0".to_string(),
        "/api/v1/search?q=harbour&limit=51".to_string(),
        "/api/v1/search?q=harbour&offset=-1".to_string(),
        "/api/v1/search?q=harbour&offset=1001".to_string(),
    ] {
        let (status, _, body) = get(uri.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {body}");
    }
}

#[tokio::test]
async fn api_errors_are_problem_json_with_a_stable_code() {
    let registry = Arc::new(
        Registry::from_yaml(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text, required: true}\n",
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(service, registry, gql, None, None, PathBuf::new(), false);
    let app = auth_router(state, false);

    let cases = [
        (
            "/api/v1/content/articles?limit=0",
            StatusCode::BAD_REQUEST,
            "invalid_limit",
        ),
        (
            "/api/v1/content/articles?limit=abc",
            StatusCode::BAD_REQUEST,
            "bad_request",
        ),
        (
            "/api/v1/content/articles/no-such-id",
            StatusCode::NOT_FOUND,
            "not_found",
        ),
    ];
    for (uri, expected_status, expected_code) in cases {
        let response = app
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), expected_status, "{uri}");
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/problem+json",
            "{uri}"
        );
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["code"], expected_code, "{uri}: {body}");
        assert_eq!(body["status"], expected_status.as_u16(), "{uri}: {body}");
    }
}

/// Contract test (ADR 0094, `seder-gri.12`): every route declared in `rest::router()` is
/// represented in `/api/v1/openapi.json` with accurate defaults, required fields, and
/// matching live envelopes.
#[tokio::test]
async fn openapi_spec_covers_every_rest_route_and_matches_live_envelopes() {
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: { type: text, required: true }
      slug: { type: slug, uses: title }
singletons:
  site:
    name: Site
    singular_name: Site
    fields:
      brand: { type: text, required: true }
forms:
  contact:
    name: Contact
    fields:
      email: { type: email, required: true }
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repo: Arc<dyn storage::Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let (app, editor_tok) = app_with_editor(registry, repo, service).await;

    let (status, _, spec) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/openapi.json")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(spec["openapi"], "3.1.0");

    // Verify every route pattern in `rest.rs::router()` is covered in OpenAPI paths.
    let rest_src = include_str!("../rest.rs");
    let paths = spec["paths"].as_object().unwrap();
    for line in rest_src.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix(".route(\"") else {
            continue;
        };
        let Some((route, _)) = rest.split_once('"') else {
            continue;
        };
        let concrete = format!(
            "/api/v1{}",
            route
                .replace(
                    "{record_type}",
                    if route.starts_with("/singletons") {
                        "site"
                    } else {
                        "articles"
                    }
                )
                .replace("{form_key}", "contact")
        );
        assert!(
            paths.contains_key(&concrete),
            "OpenAPI spec is missing REST route '{route}' (expected path '{concrete}')"
        );
    }

    // Verify key contract invariants in schemas and parameters.
    let problem_req = spec["components"]["schemas"]["SederProblemDetails"]["required"]
        .as_array()
        .unwrap();
    assert!(problem_req.iter().any(|v| v == "code"));
    let envelope_req = spec["components"]["schemas"]["SederRecordEnvelope"]["required"]
        .as_array()
        .unwrap();
    assert!(envelope_req.iter().any(|v| v == "revision"));

    let list_get = &spec["paths"]["/api/v1/content/articles"]["get"];
    let limit_param = list_get["parameters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "limit")
        .unwrap();
    assert_eq!(limit_param["schema"]["default"], 10);
    assert_eq!(limit_param["schema"]["minimum"], 1);
    assert_eq!(limit_param["schema"]["maximum"], 100);
    let meta_req = list_get["responses"]["200"]["content"]["application/json"]["schema"]
        ["properties"]["meta"]["required"]
        .as_array()
        .unwrap();
    assert!(meta_req.iter().any(|v| v == "has_next"));

    // Verify live POST + GET + 400 responses contain every required OpenAPI field.
    let (status, _, created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"Spec Check"},"publish":true}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    for field in envelope_req {
        let key = field.as_str().unwrap();
        assert!(
            created.get(key).is_some(),
            "live record missing OpenAPI required field '{key}': {created}"
        );
    }

    let (status, _, bad) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/articles?limit=999")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    for field in problem_req {
        let key = field.as_str().unwrap();
        assert!(
            bad.get(key).is_some(),
            "live problem missing OpenAPI required field '{key}': {bad}"
        );
    }
}

async fn app_with_editor(
    registry: Arc<Registry>,
    repo: Arc<dyn storage::Repository>,
    service: Arc<application::ContentService>,
) -> (Router, String) {
    let editor = User {
        id: "u-editor-contract".into(),
        username: "contract_editor".into(),
        email: None,
        role: Role::Editor,
        active: true,
        password_hash: "unused".into(),
        created_at: "1".into(),
        updated_at: "1".into(),
    };
    repo.create_user(&editor).await.unwrap();
    let (_, raw) = auth::create_user_api_token(repo.as_ref(), &editor.id, "rest", None, None)
        .await
        .unwrap();
    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(service, registry, gql, None, None, PathBuf::new(), false);
    let app = auth_router(state, false);
    (app, raw)
}

/// Contract tests for `seder-gri.3`, `seder-gri.11`, `seder-gri.14`, `seder-gri.15`,
/// `seder-gri.16`, `seder-gri.17`, and `seder-gri.13` (ADR 0094).
#[tokio::test]
async fn api_contract_etags_idempotency_write_parity_locale_matrix_and_query_params() {
    let yaml = r#"
locales:
  default: en
  supported: [en, pl, de, fr]
  fallbacks:
    fr: [de, en]
collections:
  authors:
    name: Authors
    singular_name: Author
    localisation:
      mode: shared
    fields:
      name: { type: text, required: true }
      slug: { type: slug, uses: name }
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: chain
      public_fallback: chain
    fields:
      title: { type: text, required: true, localized: true }
      subtitle: { type: text, localized: true }
      slug: { type: slug, uses: title, localized: true }
      secret_note: { type: text }
      author: { type: relation, to: authors }
webhooks:
  - name: hook
    url: https://example.invalid/hook
    events: [record.published]
    secret: test-secret
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repo: Arc<dyn storage::Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let (app, editor_tok) = app_with_editor(
        Arc::clone(&registry),
        Arc::clone(&repo),
        Arc::clone(&service),
    )
    .await;

    // Create a second role that hides `secret_note` to verify role-sensitive draft ETags.
    repo.upsert_role(storage::RoleDefinition {
        slug: "limited".into(),
        name: "Limited".into(),
        description: "Cannot see secret_note".into(),
        is_system: false,
        is_admin: false,
        created_at: "1".into(),
        updated_at: "1".into(),
    })
    .await
    .unwrap();
    repo.upsert_role_permission(storage::RolePermission {
        role_slug: "limited".into(),
        record_type: "articles".into(),
        read_scope: storage::AccessScope::All,
        create_scope: storage::AccessScope::None,
        update_scope: storage::AccessScope::None,
        publish_scope: storage::AccessScope::None,
        delete_scope: storage::AccessScope::None,
        approve_scope: storage::AccessScope::None,
        request_review_scope: storage::AccessScope::None,
        field_rules: std::collections::BTreeMap::from([(
            "secret_note".into(),
            storage::FieldAccess::Hidden,
        )]),
    })
    .await
    .unwrap();
    repo.create_user(&User {
        id: "u-limited".into(),
        username: "limited_reader".into(),
        email: None,
        role: Role::Custom("limited".into()),
        active: true,
        password_hash: "unused".into(),
        created_at: "1".into(),
        updated_at: "1".into(),
    })
    .await
    .unwrap();
    let (_, limited_tok) =
        auth::create_user_api_token(repo.as_ref(), "u-limited", "rest", None, None)
            .await
            .unwrap();

    // Create an author (shared mode) + publish.
    let (status, _, author) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/authors")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"name":"Ada","slug":"ada"},"publish":true}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let author_id = author["id"].as_str().unwrap().to_string();

    // 1. Idempotency-Key on POST create: exact retry returns same record with replayed header;
    // different body with same key returns 409 idempotency_conflict.
    let create_payload = json!({
        "data": {
            "title": "English Title",
            "subtitle": "English Subtitle",
            "slug": "english-title",
            "secret_note": "eyes-only",
            "author": author_id
        }
    })
    .to_string();
    let (s1, h1, c1) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header("idempotency-key", "create-article-1")
            .body(Body::from(create_payload.clone()))
            .unwrap(),
    )
    .await;
    assert_eq!(s1, StatusCode::CREATED);
    assert!(h1.get("idempotency-replayed").is_none());
    let (s2, h2, c2) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header("idempotency-key", "create-article-1")
            .body(Body::from(create_payload))
            .unwrap(),
    )
    .await;
    assert_eq!(s2, StatusCode::CREATED);
    assert_eq!(h2.get("idempotency-replayed").unwrap(), "true");
    assert_eq!(c1["id"], c2["id"]);
    assert_eq!(repo.list("articles", 10, 0).await.unwrap().len(), 1);

    let (s_conflict, _, conflict_body) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header("idempotency-key", "create-article-1")
            .body(Body::from(r#"{"data":{"title":"Different Payload"}}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(s_conflict, StatusCode::CONFLICT);
    assert_eq!(conflict_body["code"], "idempotency_conflict");

    let article_id = c1["id"].as_str().unwrap().to_string();

    // 2. Write response matches subsequent GET ?draft=true (seder-gri.16).
    let (s_get, _, draft_after_create) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/articles/{article_id}?draft=true"))
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s_get, StatusCode::OK);
    assert_eq!(c1, draft_after_create);

    let (s_put, _, updated) = send_json(
        &app,
        Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/content/articles/{article_id}"))
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(r#"{"data":{"title":"English Title v2"}}"#))
            .unwrap(),
    )
    .await;
    assert_eq!(s_put, StatusCode::OK);
    let (s_get2, _, draft_after_update) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/articles/{article_id}?draft=true"))
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s_get2, StatusCode::OK);
    assert_eq!(updated, draft_after_update);
    assert!(!updated["created_at"].as_str().unwrap().is_empty());

    // 3. Double publish is idempotent: one webhook, one publish audit event (seder-gri.11).
    for _ in 0..2 {
        let (sp, _, _) = send_json(
            &app,
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/content/articles/{article_id}/publish"))
                .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(sp, StatusCode::OK);
    }
    let publish_webhooks: Vec<_> = repo
        .recent_webhook_deliveries(20)
        .await
        .unwrap()
        .into_iter()
        .filter(|d| d.event == "record.published" && d.body.contains(&article_id))
        .collect();
    assert_eq!(publish_webhooks.len(), 1);
    let publish_audits: Vec<_> = repo
        .list_audit_events(50, 0)
        .await
        .unwrap()
        .into_iter()
        .filter(|a| a.action == "publish" && a.resource_id == article_id)
        .collect();
    assert_eq!(publish_audits.len(), 1);

    // 4. Localisation priority & explicit null clearing in fields mode (seder-gri.15).
    // `de` translates only `subtitle`; `fr` falls back `fr -> de -> en`, so `resolved_locale`
    // must be `de` (higher priority than `en`, regardless of alphabetical field order!).
    service
        .save_translation(
            &article_id,
            "de",
            json!({ "subtitle": "Deutscher Untertitel" }),
        )
        .await
        .unwrap();
    service
        .publish_translation(&article_id, "de")
        .await
        .unwrap();
    let (_, _, fr_view) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/articles/{article_id}?locale=fr"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(fr_view["resolved_locale"], "de");
    assert_eq!(fr_view["data"]["subtitle"], "Deutscher Untertitel");
    assert_eq!(fr_view["data"]["title"], "English Title v2");

    // Explicit `null` clears optional `subtitle` in `pl` instead of falling back to English.
    service
        .save_translation(
            &article_id,
            "pl",
            json!({ "title": "Polski", "subtitle": null }),
        )
        .await
        .unwrap();
    service
        .publish_translation(&article_id, "pl")
        .await
        .unwrap();
    let (_, _, pl_view) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/articles/{article_id}?locale=pl"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(pl_view["resolved_locale"], "pl");
    assert!(
        pl_view["data"].get("subtitle").is_none(),
        "explicit null in fields overlay must clear optional field instead of falling back: {pl_view}"
    );
    // Explicit `null` on a required field (`title`) must be rejected.
    assert!(service
        .save_translation(&article_id, "pl", json!({ "title": null }))
        .await
        .is_err());

    // 5. Consistent locale behaviour on `shared` type across list, get, and slug (seder-gri.14).
    let (sl, _, list_shared) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/authors?locale=pl")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let (sg, _, get_shared) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/authors/{author_id}?locale=pl"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let (ss, _, slug_shared) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/authors/by-slug/ada?locale=pl")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(sl, StatusCode::OK);
    assert_eq!(sg, StatusCode::OK);
    assert_eq!(ss, StatusCode::OK);
    assert_eq!(list_shared["items"][0]["resolved_locale"], "en");
    assert_eq!(get_shared["resolved_locale"], "en");
    assert_eq!(slug_shared["resolved_locale"], "en");
    assert_eq!(list_shared["items"][0]["id"], author_id);
    assert_eq!(slug_shared["id"], author_id);

    // 6. Body-hash ETags for drafts across locales/roles and for lists with 304 (seder-gri.3).
    let (_, h_en, _) = send_json(
        &app,
        Request::builder()
            .uri(format!(
                "/api/v1/content/articles/{article_id}?draft=true&locale=en"
            ))
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let (_, h_pl, _) = send_json(
        &app,
        Request::builder()
            .uri(format!(
                "/api/v1/content/articles/{article_id}?draft=true&locale=pl"
            ))
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let (_, h_limited, _) = send_json(
        &app,
        Request::builder()
            .uri(format!(
                "/api/v1/content/articles/{article_id}?draft=true&locale=en"
            ))
            .header(header::AUTHORIZATION, format!("Bearer {limited_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_ne!(h_en[header::ETAG], h_pl[header::ETAG]);
    assert_ne!(h_en[header::ETAG], h_limited[header::ETAG]);

    let (s_list, h_list, _) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/articles")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s_list, StatusCode::OK);
    let list_etag = h_list[header::ETAG].to_str().unwrap().to_string();
    let resp_304 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/content/articles")
                .header(header::IF_NONE_MATCH, &list_etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_304.status(), StatusCode::NOT_MODIFIED);

    // 7. Strict query parameters: draft expand works; markdown+expand and unknown params -> 400 (seder-gri.17).
    let (s_exp, _, draft_expanded) = send_json(
        &app,
        Request::builder()
            .uri(format!(
                "/api/v1/content/articles/{article_id}?draft=true&expand=author"
            ))
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s_exp, StatusCode::OK);
    assert_eq!(draft_expanded["_expanded"]["author"]["data"]["name"], "Ada");

    let (s_md_exp, _, _) = send_json(
        &app,
        Request::builder()
            .uri(format!(
                "/api/v1/content/articles/{article_id}?format=markdown&expand=author"
            ))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s_md_exp, StatusCode::BAD_REQUEST);

    let (s_unknown, _, _) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/articles?not_a_real_param=1")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s_unknown, StatusCode::BAD_REQUEST);
}

/// Contract test (`seder-gri.13`): `/llms.txt` and `/llms-full.txt` return 500 instead of
/// silently returning 200 with missing content when reading a type fails.
#[tokio::test]
async fn llms_endpoints_return_500_on_storage_error() {
    let empty_registry = Arc::new(Registry::from_yaml("collections: {}").unwrap());
    let populated_registry = Arc::new(
        Registry::from_yaml(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: { type: text }\n",
        )
        .unwrap(),
    );
    let repo: Arc<dyn storage::Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    // Service holds the empty registry while AppState exposes `articles`, forcing `all_published`
    // to return an error for `articles` so we can verify neither endpoint swallows it.
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&empty_registry),
        Arc::clone(&repo),
    ));
    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&populated_registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        service,
        populated_registry,
        gql,
        None,
        None,
        PathBuf::new(),
        false,
    );
    let app = Router::new()
        .merge(crate::llms::router())
        .layer(Extension(state));

    for path in ["/llms.txt", "/llms-full.txt"] {
        let resp = app
            .clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::INTERNAL_SERVER_ERROR,
            "{path} must return 500 rather than silently swallowing a type error"
        );
    }
}

/// Contract test (ADR 0095): `GET /api/v1/schema.json` and `GET /api/v1/manifest` return
/// deterministic JSON Schema 2020-12 and incremental SSG manifest payloads with strong
/// ETags, `304 Not Modified`, public-only `content_hash`, and outbound `references`.
#[tokio::test]
async fn schema_json_and_incremental_manifest_endpoints_contract() {
    let yaml = r#"
collections:
  authors:
    name: Authors
    singular_name: Author
    fields:
      name: { type: text, required: true }
      slug: { type: slug, uses: name }
  articles:
    name: Articles
    singular_name: Article
    permissions:
      hidden_from_public: [internal_note]
    fields:
      title: { type: text, required: true }
      slug: { type: slug, uses: title }
      internal_note: { type: text }
      author: { type: relation, to: authors }
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repo: Arc<dyn storage::Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let (app, editor_tok) = app_with_editor(registry, repo, service).await;

    // 1. `/api/v1/schema.json` returns JSON Schema 2020-12 with strong ETag and 304 support.
    let (s, h, schema_doc) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/schema.json")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h[header::CONTENT_TYPE], "application/schema+json");
    assert_eq!(
        schema_doc["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert!(schema_doc["$defs"]["ArticlesData"].is_object());
    let schema_etag = h[header::ETAG].to_str().unwrap().to_string();
    let s304 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/schema.json")
                .header(header::IF_NONE_MATCH, &schema_etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(s304.status(), StatusCode::NOT_MODIFIED);

    // 2. Publish author + article referencing author, with a hidden_from_public field.
    let (_, _, author) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/authors")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"name":"Ada","slug":"ada"},"publish":true}"#,
            ))
            .unwrap(),
    )
    .await;
    let author_id = author["id"].as_str().unwrap().to_string();

    let (_, _, article) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "data": {
                        "title": "SSG Incremental",
                        "slug": "ssg-incremental",
                        "internal_note": "secret-v1",
                        "author": author_id
                    },
                    "publish": true
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    let article_id = article["id"].as_str().unwrap().to_string();

    // 3. `/api/v1/manifest` lists both published items with hashes, references, and 304 ETag.
    let (sm, hm, manifest) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/manifest")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(sm, StatusCode::OK);
    assert!(manifest["schema_version"]
        .as_str()
        .unwrap()
        .starts_with("sha256:"));
    let items = manifest["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let art_entry = items
        .iter()
        .find(|i| i["id"] == article_id)
        .expect("article in manifest");
    assert_eq!(art_entry["slug"], "ssg-incremental");
    assert!(art_entry["content_hash"]
        .as_str()
        .unwrap()
        .starts_with("sha256:"));
    assert_eq!(
        art_entry["references"],
        json!([{ "type": "authors", "id": author_id }])
    );
    let manifest_etag = hm[header::ETAG].to_str().unwrap().to_string();
    let m304 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/manifest")
                .header(header::IF_NONE_MATCH, &manifest_etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(m304.status(), StatusCode::NOT_MODIFIED);

    // 4. Filter by `?type=articles`, reject unknown type with 404, and unknown query param with 400.
    let (sf, _, filtered) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/manifest?type=articles")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(sf, StatusCode::OK);
    assert_eq!(filtered["items"].as_array().unwrap().len(), 1);

    let (s404, _, _) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/manifest?type=nope")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s404, StatusCode::NOT_FOUND);

    let (s400, _, _) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/manifest?unknown=1")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s400, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn draft_etag_roundtrips_verbatim_into_if_match_and_idempotency_recovers_crash_sentinel() {
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: { type: text, required: true }
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repo: Arc<dyn storage::Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let (app, editor_tok) = app_with_editor(
        Arc::clone(&registry),
        Arc::clone(&repo),
        Arc::clone(&service),
    )
    .await;
    let editor_id = "u-editor-contract".to_string();

    // 1. Create record via REST.
    let (sc, _, created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({ "data": { "title": "Draft v1" } }).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(sc, StatusCode::CREATED);
    let article_id = created["id"].as_str().unwrap().to_string();

    // 2. Fetch draft ETag (`"1-<hex>"`) and pass it verbatim in `If-Match` on PUT and POST /publish.
    let (sg, hg, _) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/articles/{article_id}?draft=true"))
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(sg, StatusCode::OK);
    let etag_v1 = hg[header::ETAG].to_str().unwrap().to_string();
    assert!(
        etag_v1.starts_with("\"1-") && etag_v1.ends_with('"'),
        "draft ETag must carry revision prefix and hash suffix: {etag_v1}"
    );

    let (su, _, updated) = send_json(
        &app,
        Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/content/articles/{article_id}"))
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::IF_MATCH, &etag_v1)
            .body(Body::from(
                json!({ "data": { "title": "Draft v2" } }).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(
        su,
        StatusCode::OK,
        "verbatim draft ETag must satisfy If-Match"
    );
    assert_eq!(updated["revision"], 2);

    // Passing stale v1 draft ETag must fail with 409 Conflict.
    let (s_stale, _, _) = send_json(
        &app,
        Request::builder()
            .method("PUT")
            .uri(format!("/api/v1/content/articles/{article_id}"))
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::IF_MATCH, &etag_v1)
            .body(Body::from(
                json!({ "data": { "title": "Draft v3 stale" } }).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(s_stale, StatusCode::CONFLICT);

    // Fetch v2 draft ETag and publish using it verbatim in If-Match.
    let (_, hg2, _) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/articles/{article_id}?draft=true"))
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let etag_v2 = hg2[header::ETAG].to_str().unwrap().to_string();
    assert!(etag_v2.starts_with("\"2-"));
    let (sp, _, _) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri(format!("/api/v1/content/articles/{article_id}/publish"))
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::IF_MATCH, &etag_v2)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(sp, StatusCode::OK);

    // 3. Simulate a crash right after DB commit (sentinel stored in idempotency_keys, full HTTP
    // envelope not yet cached): retrying POST with the same Idempotency-Key must return the
    // existing record (201 + Idempotency-Replayed: true) and create zero duplicates.
    let payload = CreatePayload {
        data: json!({ "title": "Crash Safe Post" }),
        locale: None,
        base_id: None,
        publish: false,
    };
    let payload_bytes = serde_json::to_vec(&payload).unwrap();
    let req_hash = idempotency_hash(&payload_bytes);
    let existing = service
        .create_draft_by(
            "articles",
            json!({ "title": "Crash Safe Post" }),
            Some(editor_id.clone()),
        )
        .await
        .unwrap();
    let scope = idempotency_scope(
        &editor_id,
        "POST",
        "/api/v1/content/articles",
        "crash-recovery-key",
    );
    repo.store_idempotency_key(&storage::IdempotencyRecord {
        scope_key: scope,
        request_hash: req_hash,
        status_code: 201,
        response_body: json!({ storage::IDEMPOTENCY_CREATED_ID_SENTINEL: existing.id }).to_string(),
        created_at: application::publication_clock().unwrap_or(0).to_string(),
        claim_token: "recovery-token".into(),
    })
    .await
    .unwrap();

    let count_before = repo.list("articles", 100, 0).await.unwrap().len();
    let (sr, hr, recovered) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header("idempotency-key", "crash-recovery-key")
            .body(Body::from(payload_bytes.clone()))
            .unwrap(),
    )
    .await;
    assert_eq!(sr, StatusCode::CREATED);
    assert_eq!(hr.get("idempotency-replayed").unwrap(), "true");
    assert_eq!(recovered["id"], existing.id);
    assert_eq!(
        repo.list("articles", 100, 0).await.unwrap().len(),
        count_before,
        "retrying after sentinel commit must not create a duplicate record"
    );

    // 4. An in-progress claim (`status_code = 0`) returns 409 Conflict (`idempotency_in_progress`).
    let inflight_scope = idempotency_scope(
        &editor_id,
        "POST",
        "/api/v1/content/articles",
        "inflight-key",
    );
    let now = application::publication_clock().unwrap_or(0);
    assert!(matches!(
        repo.claim_idempotency_key(&inflight_scope, &idempotency_hash(&payload_bytes), now)
            .await
            .unwrap(),
        storage::IdempotencyClaim::Acquired { .. }
    ));
    let (si, _, inflight_body) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header("idempotency-key", "inflight-key")
            .body(Body::from(payload_bytes))
            .unwrap(),
    )
    .await;
    assert_eq!(si, StatusCode::CONFLICT);
    assert_eq!(inflight_body["code"], "idempotency_in_progress");
}

#[tokio::test]
async fn create_with_publish_recovers_crash_mid_flight_and_caches_publish_failure() {
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: { type: text, required: true }
  reviewed_docs:
    name: Reviewed Docs
    singular_name: Reviewed Doc
    workflow: approval
    fields:
      title: { type: text, required: true }
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repo: Arc<dyn storage::Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let (app, editor_tok) = app_with_editor(
        Arc::clone(&registry),
        Arc::clone(&repo),
        Arc::clone(&service),
    )
    .await;
    let editor_id = "u-editor-contract".to_string();

    // 1. Simulate a crash right after `POST /api/v1/content/articles` (`publish: true`) committed
    //    the draft + pending-publish sentinel, BEFORE publish ran.
    let payload = CreatePayload {
        data: json!({ "title": "Crash Before Publish" }),
        locale: None,
        base_id: None,
        publish: true,
    };
    let payload_bytes = serde_json::to_vec(&payload).unwrap();
    let req_hash = idempotency_hash(&payload_bytes);
    let existing = service
        .create_draft_by(
            "articles",
            json!({ "title": "Crash Before Publish" }),
            Some(editor_id.clone()),
        )
        .await
        .unwrap();
    assert!(repo.read_published(&existing.id).await.unwrap().is_none());

    let scope = idempotency_scope(
        &editor_id,
        "POST",
        "/api/v1/content/articles",
        "crash-pending-publish",
    );
    repo.store_idempotency_key(&storage::IdempotencyRecord {
        scope_key: scope,
        request_hash: req_hash,
        status_code: 201,
        response_body: json!({
            storage::IDEMPOTENCY_CREATED_ID_SENTINEL: existing.id,
            storage::IDEMPOTENCY_PENDING_PUBLISH_SENTINEL: true,
        })
        .to_string(),
        created_at: application::publication_clock().unwrap_or(0).to_string(),
        claim_token: "tok-recover-publish".into(),
    })
    .await
    .unwrap();

    let count_before = repo.list("articles", 100, 0).await.unwrap().len();
    let (sr, hr, recovered) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header("idempotency-key", "crash-pending-publish")
            .body(Body::from(payload_bytes.clone()))
            .unwrap(),
    )
    .await;
    assert_eq!(sr, StatusCode::CREATED);
    assert_eq!(hr.get("idempotency-replayed").unwrap(), "true");
    assert_eq!(recovered["id"], existing.id);
    assert_eq!(recovered["status"], "published");
    assert!(
        repo.read_published(&existing.id).await.unwrap().is_some(),
        "retrying after pending-publish sentinel must finish publishing the record"
    );
    assert_eq!(
        repo.list("articles", 100, 0).await.unwrap().len(),
        count_before,
        "recovery retry must create zero duplicates"
    );

    // 2. When `publish: true` fails synchronously (approval workflow rejects publish with 409),
    //    retrying with the same Idempotency-Key MUST replay 409 Conflict (never a false 201!).
    let approval_payload = CreatePayload {
        data: json!({ "title": "Needs Approval" }),
        locale: None,
        base_id: None,
        publish: true,
    };
    let approval_bytes = serde_json::to_vec(&approval_payload).unwrap();
    let (s1, h1, body1) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/reviewed_docs")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header("idempotency-key", "approval-create-pub-key")
            .body(Body::from(approval_bytes.clone()))
            .unwrap(),
    )
    .await;
    assert_eq!(s1, StatusCode::CONFLICT);
    assert_eq!(
        h1.get(header::CONTENT_TYPE).unwrap(),
        "application/problem+json"
    );
    assert_eq!(body1["code"], "draft_saved_not_published");
    assert_eq!(body1["errors"]["saved_revision"], 1);
    assert_eq!(repo.list("reviewed_docs", 100, 0).await.unwrap().len(), 1);

    let (s2, h2, body2) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/reviewed_docs")
            .header(header::AUTHORIZATION, format!("Bearer {editor_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header("idempotency-key", "approval-create-pub-key")
            .body(Body::from(approval_bytes))
            .unwrap(),
    )
    .await;
    assert_eq!(s2, StatusCode::CONFLICT);
    assert_eq!(h2.get("idempotency-replayed").unwrap(), "true");
    assert_eq!(
        h2.get(header::CONTENT_TYPE).unwrap(),
        "application/problem+json"
    );
    assert_eq!(body2["code"], "draft_saved_not_published");
    assert_eq!(body2["errors"]["saved_revision"], 1);
    assert_eq!(
        repo.list("reviewed_docs", 100, 0).await.unwrap().len(),
        1,
        "replaying a failed create+publish must not create a duplicate draft"
    );
}

#[tokio::test]
async fn epic7_page_of_100_with_depth2_expand_and_cross_surface_audit_parity() {
    let yaml = r#"
collections:
  teams:
    name: Teams
    singular_name: Team
    fields:
      name: { type: text, required: true }
  authors:
    name: Authors
    singular_name: Author
    fields:
      name: { type: text, required: true }
      team: { type: relation, to: teams }
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: { type: text, required: true }
      slug: { type: slug, uses: title }
      author: { type: relation, to: authors }
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repo: Arc<dyn storage::Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let gql = crate::build_schema(Arc::clone(&registry), Arc::clone(&service));
    let state = AppState::new(
        Arc::clone(&service),
        Arc::clone(&registry),
        gql,
        None,
        None,
        PathBuf::from("./themes/default/templates/record.html"),
        false,
    );

    let team = service
        .create_draft("teams", json!({ "name": "Editorial" }))
        .await
        .unwrap();
    assert!(service.publish(&team.id).await.unwrap());
    let author = service
        .create_draft("authors", json!({ "name": "Ada", "team": team.id }))
        .await
        .unwrap();
    assert!(service.publish(&author.id).await.unwrap());

    for i in 0..100usize {
        let art = service
            .create_draft(
                "articles",
                json!({
                    "title": format!("Dispatch {i:03}"),
                    "slug": format!("dispatch-{i:03}"),
                    "author": author.id,
                }),
            )
            .await
            .unwrap();
        assert!(service.publish(&art.id).await.unwrap());
    }

    let app = Router::new()
        .nest("/api/v1", super::router())
        .route("/graphql", axum::routing::post(crate::graphql_handler))
        .merge(crate::mcp::router())
        .layer(Extension(state));

    // 1. Page of 100 with depth-2 ?expand=author.team hydrates cleanly (`seder-4os.5`).
    let (status, _, body) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/articles?limit=100&expand=author.team")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 100);
    assert_eq!(items[0]["_expanded"]["author"]["data"]["name"], "Ada");
    assert_eq!(
        items[0]["_expanded"]["author"]["_expanded"]["team"]["data"]["name"],
        "Editorial"
    );
    assert_eq!(
        items[99]["_expanded"]["author"]["_expanded"]["team"]["data"]["name"],
        "Editorial"
    );

    // 2. Slug lookup via indexed `slug_claims` resolves article 99 cleanly (`seder-4os.4`).
    let (s_slug, _, slug_body) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/articles/by-slug/dispatch-099")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s_slug, StatusCode::OK, "{slug_body}");
    assert_eq!(slug_body["data"]["title"], "Dispatch 099");

    // 3. Cross-surface audit parity (`seder-4os.10`): REST, GraphQL, and MCP creates each
    //    produce identical draft state and exactly one transactional audit event.
    let editor = storage::User {
        id: "u-parity".into(),
        username: "parity-editor".into(),
        email: None,
        password_hash: "unused".into(),
        role: storage::Role::Editor,
        active: true,
        created_at: "1".into(),
        updated_at: "1".into(),
    };
    repo.create_user(&editor).await.unwrap();
    let (_, token) =
        crate::auth::create_user_api_token(repo.as_ref(), &editor.id, "parity", None, None)
            .await
            .unwrap();
    crate::mcp::save_mode(repo.as_ref(), crate::mcp::McpMode::DraftWrite)
        .await
        .unwrap();

    let before_audit = service.list_audit_events(50, 0).await.unwrap().len();

    // REST create
    let (s_rest, _, rest_created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/teams")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({ "data": { "name": "Via REST" } }).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(s_rest, StatusCode::CREATED, "{rest_created}");

    // GraphQL create
    let (s_gql, _, gql_created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/graphql")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "query": r#"mutation { createDocument(type: "teams", data: { name: "Via GraphQL" }) { id } }"#
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(s_gql, StatusCode::OK, "{gql_created}");
    assert!(gql_created["data"]["createDocument"]["id"].is_string());

    // MCP create_draft
    let (s_mcp, _, mcp_created) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/mcp")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": {
                        "name": "create_draft",
                        "arguments": {
                            "type": "teams",
                            "data": { "name": "Via MCP" }
                        }
                    }
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(s_mcp, StatusCode::OK, "{mcp_created}");

    let after_audit = service.list_audit_events(50, 0).await.unwrap();
    assert_eq!(
        after_audit.len(),
        before_audit + 3,
        "REST, GraphQL, and MCP creates must each write exactly one audit event: {after_audit:?}"
    );
    assert!(
        after_audit
            .iter()
            .take(3)
            .all(|ev| ev.actor_username == "parity-editor" && ev.resource_type == "teams"),
        "all three surfaces must attribute audit events identically: {after_audit:?}"
    );
}

#[tokio::test]
async fn live_rest_responses_validate_against_generated_openapi_schemas_and_rfc8288_links() {
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: { type: text, required: true, searchable: true }
      slug: { type: slug, uses: title }
singletons:
  site:
    name: Site
    singular_name: Site
    fields:
      brand: { type: text, required: true }
forms:
  contact:
    name: Contact
    fields:
      email: { type: email, required: true }
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repo: Arc<dyn storage::Repository> = Arc::new(
        storage::sqlite::SqliteRepository::connect(":memory:")
            .await
            .unwrap(),
    );
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let admin = User {
        id: "u-admin-standards".into(),
        username: "standards_admin".into(),
        email: None,
        role: Role::Admin,
        active: true,
        password_hash: "unused".into(),
        created_at: "1".into(),
        updated_at: "1".into(),
    };
    repo.create_user(&admin).await.unwrap();
    let (_, admin_tok) = auth::create_user_api_token(repo.as_ref(), &admin.id, "rest", None, None)
        .await
        .unwrap();
    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let state = AppState::new(
        Arc::clone(&service),
        Arc::clone(&registry),
        gql,
        None,
        None,
        PathBuf::new(),
        false,
    );
    let app = auth_router(state, false);

    // Fetch live OpenAPI 3.1.0 spec from the server.
    let (status, _, spec) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/openapi.json")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let validate_against_openapi = |path: &str,
                                    method: &str,
                                    code: &str,
                                    media: &str,
                                    payload: &Value| {
        let schema_node =
            &spec["paths"][path][method]["responses"][code]["content"][media]["schema"];
        assert!(
            schema_node.is_object(),
            "missing OpenAPI schema for {method} {path} {code} {media}"
        );
        let wrapper = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "components": spec["components"],
            "allOf": [schema_node]
        });
        let validator = jsonschema::draft202012::new(&wrapper).unwrap_or_else(|error| {
            panic!("failed to compile OpenAPI schema for {method} {path}: {error}")
        });
        let errors: Vec<String> = validator
            .iter_errors(payload)
            .map(|e| format!("{}: {e}", e.instance_path()))
            .collect();
        assert!(
            errors.is_empty(),
            "live response for {method} {path} {code} failed OpenAPI schema validation:\nerrors: {errors:?}\npayload: {payload}"
        );
    };

    // Create two published articles + singleton so pagination has multiple pages.
    let (s1, _, created1) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"Alpha Article"},"publish":true}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(s1, StatusCode::CREATED);
    validate_against_openapi(
        "/api/v1/content/articles",
        "post",
        "201",
        "application/json",
        &created1,
    );
    let first_id = created1["id"].as_str().unwrap().to_owned();

    let (s2, _, created2) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/articles")
            .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"title":"Beta Article"},"publish":true}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(s2, StatusCode::CREATED);
    validate_against_openapi(
        "/api/v1/content/articles",
        "post",
        "201",
        "application/json",
        &created2,
    );

    let (s_site, _, _) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v1/content/site")
            .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"data":{"brand":"Seder Press"},"publish":true}"#,
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(s_site, StatusCode::CREATED);

    // 1. Paginated list page 1 & page 2: validate schema + RFC 8288 Link headers.
    let (s_p1, h_p1, page1) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/articles?limit=1&offset=0&sort=title")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s_p1, StatusCode::OK);
    validate_against_openapi(
        "/api/v1/content/articles",
        "get",
        "200",
        "application/json",
        &page1,
    );
    let link_p1 = h_p1
        .get(header::LINK)
        .expect("paginated list page 1 must emit RFC 8288 Link header")
        .to_str()
        .unwrap();
    assert!(
        link_p1.contains("</api/v1/content/articles?sort=title&limit=1&offset=0>; rel=\"first\""),
        "{link_p1}"
    );
    assert!(
        link_p1.contains("</api/v1/content/articles?sort=title&limit=1&offset=1>; rel=\"next\""),
        "{link_p1}"
    );
    assert!(!link_p1.contains("rel=\"prev\""), "{link_p1}");

    let (s_p2, h_p2, page2) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/content/articles?limit=1&offset=1&sort=title")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s_p2, StatusCode::OK);
    validate_against_openapi(
        "/api/v1/content/articles",
        "get",
        "200",
        "application/json",
        &page2,
    );
    let link_p2 = h_p2
        .get(header::LINK)
        .expect("paginated list page 2 must emit RFC 8288 Link header")
        .to_str()
        .unwrap();
    assert!(link_p2.contains("rel=\"first\""), "{link_p2}");
    assert!(
        link_p2.contains("</api/v1/content/articles?sort=title&limit=1&offset=0>; rel=\"prev\""),
        "{link_p2}"
    );
    assert!(!link_p2.contains("rel=\"next\""), "{link_p2}");

    // 2. Single record & singleton responses validate against OpenAPI schemas.
    let (s_one, _, one) = send_json(
        &app,
        Request::builder()
            .uri(format!("/api/v1/content/articles/{first_id}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s_one, StatusCode::OK);
    validate_against_openapi(
        "/api/v1/content/articles/{id}",
        "get",
        "200",
        "application/json",
        &one,
    );

    let (s_sing, _, sing) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/singletons/site")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s_sing, StatusCode::OK);
    validate_against_openapi(
        "/api/v1/singletons/site",
        "get",
        "200",
        "application/json",
        &sing,
    );

    // 3. Search response validates against SederSearchResponse + emits RFC 8288 Link header.
    let (s_search, h_search, search_body) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/search?q=Article&limit=1&offset=0")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s_search, StatusCode::OK);
    validate_against_openapi(
        "/api/v1/search",
        "get",
        "200",
        "application/json",
        &search_body,
    );
    let link_search = h_search
        .get(header::LINK)
        .expect("paginated search must emit RFC 8288 Link header")
        .to_str()
        .unwrap();
    assert!(link_search.contains("rel=\"next\""), "{link_search}");

    // 4. Manifest validates against SederManifest + emits RFC 8288 rel="describedby".
    let (s_man, h_man, manifest) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/manifest")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s_man, StatusCode::OK);
    validate_against_openapi(
        "/api/v1/manifest",
        "get",
        "200",
        "application/json",
        &manifest,
    );
    assert_eq!(
        h_man.get(header::LINK).unwrap(),
        "</api/v1/schema.json>; rel=\"describedby\"; type=\"application/schema+json\""
    );

    // 5. Audit list validates against SederAuditListResponse + emits RFC 8288 Link header.
    let (s_aud, h_aud, audit_body) = send_json(
        &app,
        Request::builder()
            .uri("/api/v1/audit?limit=1&offset=0")
            .header(header::AUTHORIZATION, format!("Bearer {admin_tok}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(s_aud, StatusCode::OK);
    validate_against_openapi(
        "/api/v1/audit",
        "get",
        "200",
        "application/json",
        &audit_body,
    );
    let link_aud = h_aud
        .get(header::LINK)
        .expect("paginated audit list must emit RFC 8288 Link header")
        .to_str()
        .unwrap();
    assert!(link_aud.contains("rel=\"next\""), "{link_aud}");

    // 6. Error responses (400, 401, 404) validate against RFC 9457 SederProblemDetails.
    for (uri, expected_status, path_key, code_str) in [
        (
            "/api/v1/content/articles?limit=999",
            StatusCode::BAD_REQUEST,
            "/api/v1/content/articles",
            "400",
        ),
        (
            "/api/v1/audit",
            StatusCode::UNAUTHORIZED,
            "/api/v1/audit",
            "401",
        ),
        (
            "/api/v1/content/articles/does-not-exist",
            StatusCode::NOT_FOUND,
            "/api/v1/content/articles/{id}",
            "404",
        ),
    ] {
        let (err_status, err_headers, err_body) = send_json(
            &app,
            Request::builder().uri(uri).body(Body::empty()).unwrap(),
        )
        .await;
        assert_eq!(err_status, expected_status);
        assert_eq!(
            err_headers.get(header::CONTENT_TYPE).unwrap(),
            "application/problem+json"
        );
        validate_against_openapi(
            path_key,
            "get",
            code_str,
            "application/problem+json",
            &err_body,
        );
    }
}

/// ADR 0105: a former slug leads to its public record in the language it belonged to, and
/// never reveals a record or a slug that the public cannot read.
#[tokio::test]
async fn former_slugs_redirect_by_language_and_stay_silent_for_hidden_records() {
    async fn get(app: &Router, uri: &str) -> (StatusCode, HeaderMap, Value) {
        send_json(
            app,
            Request::builder().uri(uri).body(Body::empty()).unwrap(),
        )
        .await
    }
    let registry = Arc::new(
        Registry::from_yaml(
            r#"
locales:
  default: en
  supported: [en, de]
collections:
  pages:
    name: Pages
    singular_name: Page
    localisation: {mode: fields, fallback: default, public_fallback: default}
    fields:
      title: {type: text, localized: true}
      slug: {type: slug, localized: true}
  notes:
    name: Notes
    singular_name: Note
    permissions: {hidden_from_public: [slug]}
    fields:
      title: {type: text}
      slug: {type: slug}
"#,
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let gql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .finish();
    let app = auth_router(
        AppState::new(
            Arc::clone(&service),
            registry,
            gql,
            None,
            None,
            PathBuf::new(),
            false,
        ),
        false,
    );
    let page = service
        .create_draft("pages", json!({"title": "Prices", "slug": "prices"}))
        .await
        .unwrap()
        .id;
    service.publish(&page).await.unwrap();
    for slug in ["preise", "preisliste"] {
        service
            .save_translation(&page, "de", json!({"title": "Preise", "slug": slug}))
            .await
            .unwrap();
        service.publish_translation(&page, "de").await.unwrap();
    }
    let note = service
        .create_draft("notes", json!({"title": "Note", "slug": "secret-old"}))
        .await
        .unwrap()
        .id;
    service.publish(&note).await.unwrap();
    service
        .update_draft(&note, json!({"title": "Note", "slug": "secret-new"}))
        .await
        .unwrap();
    service.publish(&note).await.unwrap();

    let old = "/api/v1/content/pages/by-slug/preise?locale=de";
    let (status, headers, _) = get(&app, old).await;
    assert_eq!(status, StatusCode::TEMPORARY_REDIRECT);
    let location = headers[header::LOCATION].to_str().unwrap();
    assert_eq!(
        location,
        "/api/v1/content/pages/by-slug/preisliste?locale=de"
    );
    assert_eq!(get(&app, location).await.2["id"], page);

    // The German slug never was an English one, and a hidden slug field stays hidden.
    for unknown in [
        "/api/v1/content/pages/by-slug/preise",
        "/api/v1/content/notes/by-slug/secret-old",
    ] {
        assert_eq!(
            get(&app, unknown).await.0,
            StatusCode::NOT_FOUND,
            "{unknown}"
        );
    }

    let expected = json!([
        {"type": "pages", "id": page, "locale": "de", "from": "preise", "to": "preisliste"}
    ]);
    for list in [
        "/api/v1/redirects",
        "/api/v1/redirects?type=pages",
        "/api/v1/redirects?type=pages&locale=de",
    ] {
        let (status, headers, body) = get(&app, list).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(body["items"], expected, "{list}");
        assert_eq!(
            body["meta"],
            json!({"limit": 100, "offset": 0, "count": 1, "has_next": false})
        );
        let (status, _, _) = send_json(
            &app,
            Request::builder()
                .uri(list)
                .header(header::IF_NONE_MATCH, &headers[header::ETAG])
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_MODIFIED);
    }
    for (uri, status) in [
        ("/api/v1/redirects?locale=en", StatusCode::OK),
        ("/api/v1/redirects?offset=1", StatusCode::OK),
    ] {
        let (actual, _, body) = get(&app, uri).await;
        assert_eq!((actual, &body["items"]), (status, &json!([])), "{uri}");
    }
    for (uri, status) in [
        ("/api/v1/redirects?type=missing", StatusCode::NOT_FOUND),
        ("/api/v1/redirects?locale=xx", StatusCode::BAD_REQUEST),
        ("/api/v1/redirects?limit=0", StatusCode::BAD_REQUEST),
    ] {
        assert_eq!(get(&app, uri).await.0, status, "{uri}");
    }

    // GraphQL cannot redirect, so it returns the record with its present slug.
    let (_, _, graphql) = send_json(
        &app,
        Request::builder()
            .method("POST")
            .uri("/graphql")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                r#"{"query":"{ getDocumentBySlug(type: \"pages\", slug: \"preise\", locale: \"de\") { id data } }"}"#,
            ))
            .unwrap(),
    )
    .await;
    let document = &graphql["data"]["getDocumentBySlug"];
    assert_eq!(document["id"], page, "{graphql}");
    assert_eq!(document["data"]["slug"], "preisliste");

    // Not public: the same answer as for an unknown slug. Public again: it works again.
    service.unpublish(&page).await.unwrap();
    assert_eq!(get(&app, old).await.0, StatusCode::NOT_FOUND);
    assert_eq!(get(&app, "/api/v1/redirects").await.2["items"], json!([]));
    service.publish(&page).await.unwrap();
    assert_eq!(get(&app, old).await.0, StatusCode::TEMPORARY_REDIRECT);

    // A live slug wins over a former one.
    let other = service
        .create_draft("pages", json!({"title": "Other", "slug": "other"}))
        .await
        .unwrap()
        .id;
    service.publish(&other).await.unwrap();
    service
        .save_translation(&other, "de", json!({"title": "Neu", "slug": "preise"}))
        .await
        .unwrap();
    service.publish_translation(&other, "de").await.unwrap();
    let (status, _, body) = get(&app, old).await;
    assert_eq!((status, &body["id"]), (StatusCode::OK, &json!(other)));
}

/// ADR 0106: a limited token never does more than its role, on any interface, and cannot get
/// around the limit with a preview link or a replayed response.
#[tokio::test]
#[expect(clippy::too_many_lines, reason = "one token story across interfaces")]
async fn a_limited_token_stays_within_its_role_on_every_interface() {
    async fn call(
        app: &Router,
        method: &str,
        uri: &str,
        token: &str,
        key: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(key) = key {
            request = request.header("idempotency-key", key);
        }
        let body = if body.is_null() {
            Body::empty()
        } else {
            Body::from(body.to_string())
        };
        let (status, _, body) = send_json(app, request.body(body).unwrap()).await;
        (status, body)
    }

    let yaml = r"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: { type: text, required: true }
      secret_note: { type: text }
";
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(application::ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let gql = crate::build_schema(Arc::clone(&registry), Arc::clone(&service));
    let state = AppState::new(
        Arc::clone(&service),
        registry,
        gql,
        None,
        None,
        PathBuf::new(),
        false,
    );
    let app = Router::new()
        .nest("/api/v1", super::router())
        .route("/graphql", axum::routing::post(crate::graphql_handler))
        .merge(crate::mcp::router())
        .layer(Extension(state));
    crate::mcp::save_mode(repo.as_ref(), crate::mcp::McpMode::DraftWrite)
        .await
        .unwrap();
    repo.create_user(&User {
        id: "u-root".into(),
        username: "root".into(),
        email: None,
        password_hash: "unused".into(),
        role: Role::Admin,
        active: true,
        created_at: "1".into(),
        updated_at: "1".into(),
    })
    .await
    .unwrap();
    repo.upsert_role(storage::RoleDefinition {
        slug: "drafter".into(),
        name: "Drafter".into(),
        description: String::new(),
        is_system: false,
        is_admin: false,
        created_at: "1".into(),
        updated_at: "1".into(),
    })
    .await
    .unwrap();
    repo.upsert_role_permission(storage::RolePermission {
        role_slug: "drafter".into(),
        record_type: "articles".into(),
        read_scope: storage::AccessScope::All,
        create_scope: storage::AccessScope::All,
        update_scope: storage::AccessScope::None,
        publish_scope: storage::AccessScope::None,
        delete_scope: storage::AccessScope::None,
        approve_scope: storage::AccessScope::None,
        request_review_scope: storage::AccessScope::None,
        field_rules: std::collections::BTreeMap::from([(
            "secret_note".into(),
            storage::FieldAccess::Hidden,
        )]),
    })
    .await
    .unwrap();
    let mut tokens = Vec::new();
    for (role, expires_at) in [
        (None, None),
        (Some(Role::Viewer), None),
        (Some(Role::Custom("drafter".into())), None),
        (None, Some(1)),
    ] {
        let (_, raw) = auth::create_user_api_token(repo.as_ref(), "u-root", "t", role, expires_at)
            .await
            .unwrap();
        tokens.push(raw);
    }
    let [full, viewer, drafter, expired] = tokens.as_slice() else {
        panic!("four tokens");
    };

    let articles = "/api/v1/content/articles";
    let data = json!({ "data": { "title": "Plan", "secret_note": "eyes only" } });
    let (status, created) = call(&app, "POST", articles, full, Some("k1"), data.clone()).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let one = format!("{articles}/{}", created["id"].as_str().unwrap());

    // REST: reading is allowed, everything else names the token's role.
    let draft = format!("{one}?draft=true");
    let (status, read) = call(&app, "GET", &draft, viewer, None, Value::Null).await;
    assert_eq!(
        (status, &read["data"]["title"]),
        (StatusCode::OK, &json!("Plan"))
    );
    let (_, read) = call(&app, "GET", &draft, drafter, None, Value::Null).await;
    assert_eq!(read["data"].get("secret_note"), None, "{read}");
    for (method, uri) in [
        ("POST", articles.to_string()),
        ("PUT", one.clone()),
        ("DELETE", one.clone()),
        ("POST", format!("{one}/publish")),
    ] {
        let (status, body) = call(&app, method, &uri, viewer, None, data.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}: {body}");
        assert!(
            body["detail"]
                .as_str()
                .unwrap()
                .contains("Token role 'viewer'"),
            "{body}"
        );
    }
    let (status, _) = call(&app, "GET", "/api/v1/audit", full, None, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(&app, "GET", "/api/v1/audit", viewer, None, Value::Null).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // A stored response of the full token holds the hidden field. The limited one must not get it.
    let (status, replay) = call(&app, "POST", articles, drafter, Some("k1"), data.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{replay}");
    let plain = json!({ "data": { "title": "Other" } });
    let (_, first) = call(&app, "POST", articles, full, Some("k2"), plain.clone()).await;
    let (status, second) = call(&app, "POST", articles, drafter, Some("k2"), plain).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_ne!(first["id"], second["id"], "responses are kept per limit");

    // A preview link shows what the token may read, not what its owner may.
    let link = format!("{one}/preview-token");
    for (token, sees_note) in [(full, true), (drafter, false)] {
        let (status, minted) = call(&app, "POST", &link, token, None, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{minted}");
        let (status, shown) = call(
            &app,
            "GET",
            minted["preview_api_url"].as_str().unwrap(),
            "",
            None,
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            shown["data"].get("secret_note").is_some(),
            sees_note,
            "{shown}"
        );
    }

    // GraphQL: a custom role may do what its rules allow, and no more.
    let create = json!({
        "query": "mutation { createDocument(type: \"articles\", data: { title: \"G\" }, publish: false) { id } }"
    });
    let (_, refused) = call(&app, "POST", "/graphql", viewer, None, create.clone()).await;
    assert_eq!(
        refused["errors"][0]["extensions"]["code"], "FORBIDDEN",
        "{refused}"
    );
    let (_, allowed) = call(&app, "POST", "/graphql", drafter, None, create.clone()).await;
    assert!(allowed["errors"].is_null(), "{allowed}");
    let (_, refused) = call(&app, "POST", "/graphql", expired, None, create).await;
    assert_eq!(
        refused["errors"][0]["extensions"]["code"], "UNAUTHENTICATED",
        "{refused}"
    );

    // MCP: the tool list follows the rights, including those of a custom role.
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    for (token, writes) in [(full, true), (viewer, false), (drafter, true)] {
        let (_, listed) = call(&app, "POST", "/mcp", token, None, list.clone()).await;
        assert_eq!(
            listed.to_string().contains("create_draft"),
            writes,
            "{listed}"
        );
    }
    let write = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "create_draft", "arguments": { "type": "articles", "data": { "title": "M" } } }
    });
    let (_, refused) = call(&app, "POST", "/mcp", viewer, None, write).await;
    assert!(
        refused.to_string().contains("Token role 'viewer'"),
        "{refused}"
    );

    // An expired token says so.
    let (status, body) = call(&app, "GET", &draft, expired, None, Value::Null).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["detail"], "The supplied bearer token has expired.");
    let (status, body) = call(&app, "POST", "/mcp", expired, None, list).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.to_string().contains("has expired"), "{body}");
}
