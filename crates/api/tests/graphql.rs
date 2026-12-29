use application::ContentService;
use async_graphql::{EmptySubscription, Request, Schema, Variables};
use schema::Registry;
use std::sync::Arc;
use storage::{sqlite::SqliteRepository, Repository};

mod graphql {
    include!("../src/graphql.rs");
}
use graphql::{MutationAccess, MutationRoot, QueryRoot};

#[expect(
    clippy::unwrap_used,
    reason = "test helper: a failed fixture should abort the test"
)]
async fn create_test_schema() -> Schema<QueryRoot, MutationRoot, EmptySubscription> {
    let yaml = r#"
locales:
  default: en
  supported: [en, pl]
collections:
  articles:
    name: Articles
    singular_name: Article
    taxonomies: [categories, labels]
    fields:
      title:
        type: text
        required: true
        max_length: 100
      summary:
        type: textarea
        max_length: 1000
      body:
        type: richtext
      clip:
        type: video
      prices:
        type: table
        header: column
        max_rows: 2
      status:
        type: select
        options:
          draft: Draft
          published: Published
        default: draft
      published:
        type: boolean
        default: false
      views:
        type: integer
        min: 0
      slug:
        type: slug
        uses: title
      publication_date:
        type: date
      published_at:
        type: datetime
      rating:
        type: number
        min: 0
        max: 5
      email:
        type: email
      links:
        type: collection
        fields:
          website:
            type: url
            required: true
            default: "HTTPS://Bücher.example/Über"
      topics:
        type: select
        multiple: true
        limit: 2
        options: {news: News, guide: Guide}
        default: [guide, news]
      reviewer:
        type: relation
        to: reviewers
        filter: {active: true}
      primary_category:
        type: relation
        to: categories
      labels:
        type: relation
        to: labels
      body_blocks:
        type: block
        blocks:
          text:
            fields:
              content: {type: textarea, required: true}
              url: {type: url, default: "https://example.com/intro"}
          quote:
            fields:
              content: {type: textarea, required: true}
              source: {type: relation, to: articles}
              category: {type: relation, to: categories}
          cta:
            component: calls_to_action
  reviewers:
    name: Reviewers
    singular_name: Reviewer
    fields:
      name: {type: text, required: true}
      active: {type: boolean}
taxonomies:
  categories:
    name: Categories
    singular_name: Category
    hierarchical: true
    fields:
      name: {type: text, required: true}
  labels:
    name: Labels
    singular_name: Label
    fields:
      name: {type: text, required: true}
      parent: {type: text}
components:
  calls_to_action:
    name: Calls to action
    singular_name: Call to action
    fields:
      label: {type: text, required: true}
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());

    let repo = SqliteRepository::connect(":memory:").await.unwrap();
    let repo: Arc<dyn Repository> = Arc::new(repo);
    let service = Arc::new(ContentService::new(Arc::clone(&registry), repo));

    Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(registry)
        .data(service)
        .data(MutationAccess(true))
        .finish()
}

#[tokio::test]
async fn test_graphql_valid_document() {
    let schema = create_test_schema().await;
    let query = r#"
        query {
            validateDocument(type: "articles", data: {title: "Hello", published: false, views: 0}) {
                valid
                errors { path message }
            }
        }
    "#;

    let response = schema.execute(Request::new(query)).await;
    let data = response.data.into_json().unwrap();

    assert_eq!(data["validateDocument"]["valid"], true);
    assert_eq!(
        data["validateDocument"]["errors"].as_array().unwrap().len(),
        0
    );
}

#[tokio::test]
async fn test_graphql_missing_required() {
    let schema = create_test_schema().await;
    let query = r#"
        query {
            validateDocument(type: "articles", data: {published: false}) {
                valid
                errors { path message }
            }
        }
    "#;

    let response = schema.execute(Request::new(query)).await;
    let data = response.data.into_json().unwrap();

    assert_eq!(data["validateDocument"]["valid"], false);
    let errors = data["validateDocument"]["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0]["path"], "title");
    assert_eq!(errors[0]["message"], "required field missing");
}

#[tokio::test]
async fn test_graphql_max_length_violation() {
    let schema = create_test_schema().await;
    let long_title = "x".repeat(101);
    let query = format!(
        r#"
        query {{
            validateDocument(type: "articles", data: {{title: "{}"}}) {{
                valid
                errors {{ path message }}
            }}
        }}
    "#,
        long_title
    );

    let response = schema.execute(Request::new(query)).await;
    let data = response.data.into_json().unwrap();

    assert_eq!(data["validateDocument"]["valid"], false);
    let errors = data["validateDocument"]["errors"].as_array().unwrap();
    assert_eq!(errors[0]["path"], "title");
    assert!(errors[0]["message"]
        .as_str()
        .unwrap()
        .contains("max_length"));
}

#[tokio::test]
async fn test_graphql_unknown_field() {
    let schema = create_test_schema().await;
    let query = r#"
        query {
            validateDocument(type: "articles", data: {title: "OK", unknown: "bad"}) {
                valid
                errors { path message }
            }
        }
    "#;

    let response = schema.execute(Request::new(query)).await;
    let data = response.data.into_json().unwrap();

    assert_eq!(data["validateDocument"]["valid"], false);
    let errors = data["validateDocument"]["errors"].as_array().unwrap();
    assert_eq!(errors[0]["path"], "unknown");
    assert_eq!(errors[0]["message"], "unknown field");
}

#[tokio::test]
async fn test_graphql_create_document() {
    let schema = create_test_schema().await;
    let query = r#"
        mutation {
            createDocument(publish: true, type: "articles", data: {title: "Test Article", summary: "A short summary", status: "published", published: true, views: 42}) {
                id
                type
                data
            }
        }
    "#;

    let response = schema.execute(Request::new(query)).await;
    let data = response.data.into_json().unwrap();

    assert_eq!(data["createDocument"]["type"], "articles");
    assert_eq!(data["createDocument"]["data"]["title"], "Test Article");
    assert_eq!(data["createDocument"]["data"]["published"], true);
    assert_eq!(data["createDocument"]["data"]["views"], 42);
    assert_eq!(data["createDocument"]["data"]["summary"], "A short summary");
    assert_eq!(data["createDocument"]["data"]["status"], "published");
}

#[tokio::test]
async fn publishing_scalar_fields_round_trip_through_graphql() {
    let schema = create_test_schema().await;
    let response = schema
        .execute(
            r#"mutation {
                createDocument(type: "articles", publish: false, data: {
                    title: "Zażółć gęślą jaźń", publication_date: "2026-12-13",
                    published_at: "2026-12-13T12:15:30.123+02:00", rating: 4.5
                }) { id data }
            }"#,
        )
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let created = response.data.into_json().unwrap();
    let id = created["createDocument"]["id"].as_str().unwrap();
    let data = &created["createDocument"]["data"];
    assert_eq!(data["slug"], "zazolc-gesla-jazn");
    assert_eq!(data["publication_date"], "2026-12-13");
    assert_eq!(data["published_at"], "2026-12-13T10:15:30.123Z");
    assert_eq!(data["rating"], 4.5);

    let response = schema
        .execute(format!(
            r#"mutation {{
                updateDocument(id: "{id}", publish: false, data: {{
                    title: "Changed title", slug: "Własny Slug", rating: 4
                }}) {{ data }}
            }}"#,
        ))
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let updated = response.data.into_json().unwrap();
    assert_eq!(updated["updateDocument"]["data"]["slug"], "wlasny-slug");
    assert_eq!(updated["updateDocument"]["data"]["rating"], 4);

    let response = schema
        .execute(format!(
            r#"mutation {{ updateDocument(publish: true, id: "{id}", data: {{title: "Changed again", slug: 123}}) {{ id }} }}"#,
        ))
        .await;
    assert!(response.errors[0].message.contains("expected string slug"));

    let response = schema
        .execute(format!(r#"mutation {{ publishDocument(id: "{id}") }}"#))
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    assert_eq!(response.data.into_json().unwrap()["publishDocument"], true);
    let response = schema
        .execute(format!(r#"{{ getDocument(id: "{id}") {{ data }} }}"#))
        .await;
    assert_eq!(
        response.data.into_json().unwrap()["getDocument"]["data"],
        updated["updateDocument"]["data"]
    );
}

#[tokio::test]
async fn address_fields_round_trip_through_graphql() {
    let schema = create_test_schema().await;
    let result = schema
        .execute(
            r#"mutation {
            createDocument(type: "articles", publish: false, data: {
                title: "Contact", email: "Editor+News@Bücher.example", links: [{}]
            }) { id data }
        }"#,
        )
        .await;
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let created = result.data.into_json().unwrap();
    let id = created["createDocument"]["id"].as_str().unwrap();
    let data = &created["createDocument"]["data"];
    assert_eq!(data["email"], "Editor+News@Bücher.example");
    assert_eq!(data["links"][0]["website"], "HTTPS://Bücher.example/Über");

    let result = schema
        .execute(format!(
            r#"mutation {{
            updateDocument(publish: true, id: "{id}", data: {{
                title: "Contact", email: 12, links: [{{website: "ftp://example.com"}}]
            }}) {{ id }}
        }}"#
        ))
        .await;
    assert!(result.errors[0].message.contains("path: \"email\""));
    assert!(result.errors[0].message.contains("links[0].website"));

    let result = schema
        .execute(format!(r#"mutation {{ publishDocument(id: "{id}") }}"#))
        .await;
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let result = schema
        .execute(format!(r#"{{ getDocument(id: "{id}") {{ data }} }}"#))
        .await;
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(
        &result.data.into_json().unwrap()["getDocument"]["data"],
        data
    );
}

#[tokio::test]
async fn multiple_select_preserves_order_and_can_clear_a_default_through_graphql() {
    let schema = create_test_schema().await;
    let created = schema
        .execute(
            r#"mutation {
        createDocument(type: "articles", publish: false, data: {title: "Choices"}) { id data }
    }"#,
        )
        .await;
    assert!(created.errors.is_empty(), "{:?}", created.errors);
    let created = created.data.into_json().unwrap();
    let id = created["createDocument"]["id"].as_str().unwrap();
    assert_eq!(
        created["createDocument"]["data"]["topics"],
        serde_json::json!(["guide", "news"])
    );
    assert_eq!(created["createDocument"]["data"]["status"], "draft");

    for (submitted, expected) in [
        (r#"["news", "guide"]"#, serde_json::json!(["news", "guide"])),
        ("[]", serde_json::json!([])),
    ] {
        let updated = schema
            .execute(format!(
                r#"mutation {{
            updateDocument(publish: true, id: "{id}", data: {{title: "Choices", topics: {submitted}}}) {{ data }}
        }}"#
            ))
            .await;
        assert!(updated.errors.is_empty(), "{:?}", updated.errors);
        let updated = updated.data.into_json().unwrap();
        assert_eq!(updated["updateDocument"]["data"]["topics"], expected);
    }

    let invalid = schema
        .execute(format!(
            r#"mutation {{
        updateDocument(publish: true, id: "{id}", data: {{title: "Choices", topics: ["news", "news"]}}) {{ id }}
    }}"#
        ))
        .await;
    assert!(invalid.errors[0].message.contains("topics[1]"));

    let public = schema
        .execute(format!(r#"{{ getDocument(id: "{id}") {{ data }} }}"#))
        .await;
    assert!(public.errors.is_empty(), "{:?}", public.errors);
    assert_eq!(
        public.data.into_json().unwrap()["getDocument"]["data"]["topics"],
        serde_json::json!([])
    );
}

#[tokio::test]
async fn typed_blocks_keep_variants_order_and_relations_through_graphql() {
    let schema = create_test_schema().await;
    let result = schema
        .execute(
            r#"mutation {
        createDocument(type: "articles", publish: false, data: {title: "Blocks"}) { id }
    }"#,
        )
        .await;
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let created = result.data.into_json().unwrap();
    let id = created["createDocument"]["id"].as_str().unwrap();
    let mut entries = serde_json::json!([
        {"type": "text", "data": {"content": "Opening"}},
        {"type": "quote", "data": {"content": "Keep going.", "source": id}},
        {"type": "text", "data": {"content": "Closing"}}
    ]);
    let update = |entries| {
        Request::new(
            r#"mutation($id: String!, $data: JSON!) {
            updateDocument(publish: true, id: $id, data: $data) { data }
        }"#,
        )
        .variables(Variables::from_json(serde_json::json!({
            "id": id, "data": {"title": "Blocks", "body_blocks": entries}
        })))
    };
    let valid = schema.execute(update(entries.clone())).await;
    assert!(valid.errors.is_empty(), "{:?}", valid.errors);
    let valid = valid.data.into_json().unwrap();
    let stored = &valid["updateDocument"]["data"]["body_blocks"];
    assert_eq!(stored[0]["data"]["url"], "https://example.com/intro");
    assert_eq!(stored[1], entries[1]);
    assert_eq!(stored[2]["data"]["content"], "Closing");

    entries[1]["data"]["source"] = serde_json::json!("unavailable");
    let invalid = schema.execute(update(entries.clone())).await;
    assert!(
        invalid.errors[0]
            .message
            .contains("body_blocks[1].data.source"),
        "{:?}",
        invalid.errors
    );
    entries[1]["type"] = serde_json::json!("unknown");
    let invalid = schema.execute(update(entries)).await;
    assert!(invalid.errors[0].message.contains("body_blocks[1].type"));

    let public = schema
        .execute(format!(r#"{{ getDocument(id: "{id}") {{ data }} }}"#))
        .await;
    assert!(public.errors.is_empty(), "{:?}", public.errors);
    assert_eq!(
        &public.data.into_json().unwrap()["getDocument"]["data"]["body_blocks"],
        stored
    );
}

#[tokio::test]
async fn deleting_referenced_document_checks_draft_and_published_block_payloads() {
    let schema = create_test_schema().await;
    let target = schema
        .execute(
            r#"mutation {
        createDocument(publish: true, type: "articles", data: {title: "Target"}) { id }
    }"#,
        )
        .await;
    assert!(target.errors.is_empty(), "{:?}", target.errors);
    let target = target.data.into_json().unwrap();
    let id = target["createDocument"]["id"].as_str().unwrap();
    let create_host = format!(
        r#"mutation {{
        createDocument(type: "articles", publish: false, data: {{
            title: "Host", body_blocks: [
                {{type: "text", data: {{content: "{id}"}}}},
                {{type: "quote", data: {{content: "Opening", source: "{id}"}}}}
            ]
        }}) {{ id }}
    }}"#
    );
    let host = schema.execute(create_host).await;
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let host = host.data.into_json().unwrap();
    let host_id = host["createDocument"]["id"].as_str().unwrap();
    let delete = format!(r#"mutation {{ deleteDocument(id: "{id}") }}"#);

    let blocked = schema.execute(&delete).await;
    let message = &blocked.errors[0].message;
    assert!(message.contains("current document"));
    assert!(message.contains(host_id));
    assert!(message.contains("body_blocks[1].data.source"));

    let publish_host = format!(r#"mutation {{ publishDocument(id: "{host_id}") }}"#);
    let publish = schema.execute(&publish_host).await;
    assert!(publish.errors.is_empty(), "{:?}", publish.errors);
    let update = schema
        .execute(format!(
            r#"mutation {{
        updateDocument(id: "{host_id}", publish: false, data: {{
            title: "Host", body_blocks: [{{type: "text", data: {{content: "{id}"}}}}]
        }}) {{ id }}
    }}"#
        ))
        .await;
    assert!(update.errors.is_empty(), "{:?}", update.errors);
    let blocked = schema.execute(&delete).await;
    let message = &blocked.errors[0].message;
    assert!(message.contains("published snapshot"));
    assert!(message.contains(host_id));
    assert!(message.contains("body_blocks[1].data.source"));
    let published = schema
        .execute(format!(r#"{{ getDocument(id: "{id}") {{ id }} }}"#))
        .await;
    assert!(published.errors.is_empty());
    assert_eq!(published.data.into_json().unwrap()["getDocument"]["id"], id);

    let update_target = schema.execute(format!(r#"mutation {{
        updateDocument(publish: true, id: "{id}", data: {{
            title: "Target", body_blocks: [{{type: "quote", data: {{content: "Self", source: "{id}"}}}}]
        }}) {{ id }}
    }}"#)).await;
    assert!(
        update_target.errors.is_empty(),
        "{:?}",
        update_target.errors
    );
    let publish = schema.execute(&publish_host).await;
    assert!(publish.errors.is_empty(), "{:?}", publish.errors);
    let deleted = schema.execute(&delete).await;
    assert!(deleted.errors.is_empty(), "{:?}", deleted.errors);
    assert_eq!(deleted.data.into_json().unwrap()["deleteDocument"], true);
    let missing = schema.execute(&delete).await;
    assert!(missing.errors.is_empty());
    assert_eq!(missing.data.into_json().unwrap()["deleteDocument"], false);
}

#[tokio::test]
async fn component_references_validate_target_type_and_protect_deletion_in_graphql() {
    let schema = create_test_schema().await;
    let component = schema
        .execute(
            r#"mutation {
        createDocument(type: "calls_to_action", publish: false, data: {label: "Join"}) { id }
    }"#,
        )
        .await;
    assert!(component.errors.is_empty(), "{:?}", component.errors);
    let component = component.data.into_json().unwrap();
    let id = component["createDocument"]["id"].as_str().unwrap();
    let host = schema
        .execute(format!(
            r#"mutation {{
        createDocument(publish: true, type: "articles", data: {{title: "Host", body_blocks: [
            {{type: "text", data: {{content: "Opening"}}}},
            {{type: "cta", ref: "{id}"}}
        ]}}) {{ id data }}
    }}"#
        ))
        .await;
    assert!(host.errors.is_empty(), "{:?}", host.errors);
    let host = host.data.into_json().unwrap();
    let host_id = host["createDocument"]["id"].as_str().unwrap();
    assert_eq!(
        host["createDocument"]["data"]["body_blocks"][1],
        serde_json::json!({"type":"cta", "ref":id})
    );

    for target in [host_id, "missing"] {
        let rejected = schema.execute(format!(r#"mutation {{
            createDocument(publish: true, type: "articles", data: {{title: "Invalid", body_blocks: [{{type: "cta", ref: "{target}"}}]}}) {{ id }}
        }}"#)).await;
        assert!(rejected.errors[0].message.contains("body_blocks[0].ref"));
        assert!(rejected.errors[0].message.contains("calls_to_action"));
    }
    let delete = format!(r#"mutation {{ deleteDocument(id: "{id}") }}"#);
    let blocked = schema.execute(&delete).await;
    assert!(blocked.errors[0].message.contains("body_blocks[1].ref"));
    let updated = schema.execute(format!(r#"mutation {{
        updateDocument(id: "{host_id}", publish: false, data: {{title: "Host", body_blocks: []}}) {{ id }}
    }}"#)).await;
    assert!(updated.errors.is_empty(), "{:?}", updated.errors);
    let blocked = schema.execute(&delete).await;
    assert!(blocked.errors[0].message.contains("published snapshot"));
    let locale = schema
        .execute(
            r#"mutation {
        createDocument(publish: true, type: "calls_to_action", locale: "pl", data: {label: "Dołącz"}) { id }
    }"#,
        )
        .await;
    assert!(locale.errors[0].message.contains("shared values"));
}

#[tokio::test]
async fn test_graphql_rejects_unknown_select_option() {
    let schema = create_test_schema().await;
    let query = r#"
        mutation {
            createDocument(publish: true, type: "articles", data: {title: "Test", status: "hidden"}) {
                id
            }
        }
    "#;

    let response = schema.execute(Request::new(query)).await;
    assert!(response.errors[0]
        .message
        .contains("value is not one of the configured options"));
}

#[tokio::test]
async fn test_graphql_crud_flow() {
    let schema = create_test_schema().await;

    // Create
    let create_query = r#"
        mutation {
            createDocument(publish: true, type: "articles", data: {title: "CRUD Test", published: false, views: 0}) {
                id
                type
                data
            }
        }
    "#;
    let response = schema.execute(Request::new(create_query)).await;
    let data = response.data.into_json().unwrap();
    let id = data["createDocument"]["id"].as_str().unwrap().to_string();

    // Read
    let read_query = format!(
        r#"query {{ getDocument(id: "{}") {{ id type data }} }}"#,
        id
    );
    let response = schema.execute(Request::new(read_query)).await;
    let data = response.data.into_json().unwrap();
    assert_eq!(data["getDocument"]["data"]["title"], "CRUD Test");

    // Update
    let update_query = format!(
        r#"mutation {{ updateDocument(publish: true, id: "{}", data: {{title: "Updated", published: true, views: 10}}) {{ id data }} }}"#,
        id
    );
    let response = schema.execute(Request::new(update_query)).await;
    let data = response.data.into_json().unwrap();
    assert_eq!(data["updateDocument"]["data"]["title"], "Updated");

    // Delete
    let delete_query = format!(r#"mutation {{ deleteDocument(id: "{}") }}"#, id);
    let response = schema.execute(Request::new(delete_query)).await;
    let data = response.data.into_json().unwrap();
    assert_eq!(data["deleteDocument"], true);

    // Verify deleted
    let read_query = format!(r#"query {{ getDocument(id: "{}") {{ id }} }}"#, id);
    let response = schema.execute(Request::new(read_query)).await;
    let data = response.data.into_json().unwrap();
    assert!(data["getDocument"].is_null());
}

#[tokio::test]
async fn test_graphql_list_documents() {
    let schema = create_test_schema().await;

    // Create multiple documents
    for i in 1..=3 {
        let query = format!(
            r#"mutation {{ createDocument(publish: true, type: "articles", data: {{title: "Article {}", published: true, views: {}}}) {{ id }} }}"#,
            i,
            i * 10
        );
        schema.execute(Request::new(query)).await;
    }

    // List all
    let list_query = r#"query { listDocuments(type: "articles") { id type data } }"#;
    let response = schema.execute(Request::new(list_query)).await;
    let data = response.data.into_json().unwrap();
    let docs = data["listDocuments"].as_array().unwrap();
    assert_eq!(docs.len(), 3);
}

#[tokio::test]
async fn test_graphql_list_options_defaults() {
    let schema = create_test_schema().await;

    for views in 0..12 {
        let query = format!(
            r#"mutation {{ createDocument(publish: true, type: "articles", data: {{title: "Article {}", published: true, views: {}}}) {{ id }} }}"#,
            views, views
        );
        schema.execute(Request::new(query)).await;
    }

    let query = r#"query { listDocuments(type: "articles", options: {sortBy: "views"}) { data } }"#;
    let response = schema.execute(Request::new(query)).await;
    assert!(response.errors.is_empty());
    let data = response.data.into_json().unwrap();
    let docs = data["listDocuments"].as_array().unwrap();
    assert_eq!(docs.len(), 10);
    assert_eq!(docs[0]["data"]["views"], 0);
    assert_eq!(docs[9]["data"]["views"], 9);
}

#[tokio::test]
async fn test_graphql_list_options_pagination() {
    let schema = create_test_schema().await;

    for (title, views) in [("First", 10), ("Second", 20), ("Third", 30)] {
        let query = format!(
            r#"mutation {{ createDocument(publish: true, type: "articles", data: {{title: "{}", published: true, views: {}}}) {{ id }} }}"#,
            title, views
        );
        schema.execute(Request::new(query)).await;
    }

    let query = r#"query { listDocuments(type: "articles", options: {sortBy: "views", sortOrder: "asc", limit: 1, offset: 1}) { data } }"#;
    let response = schema.execute(Request::new(query)).await;
    assert!(response.errors.is_empty());
    let data = response.data.into_json().unwrap();
    let docs = data["listDocuments"].as_array().unwrap();
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0]["data"]["views"], 20);
}

#[tokio::test]
async fn test_graphql_list_options_introspection() {
    let schema = create_test_schema().await;

    let query = r#"{ __type(name: "ListDocumentsOptions") { kind inputFields { name } } }"#;
    let response = schema.execute(Request::new(query)).await;
    assert!(response.errors.is_empty());
    let data = response.data.into_json().unwrap();
    let input_type = &data["__type"];
    assert_eq!(input_type["kind"], "INPUT_OBJECT");

    let mut fields: Vec<&str> = input_type["inputFields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|field| field["name"].as_str().unwrap())
        .collect();
    fields.sort_unstable();
    assert_eq!(
        fields,
        [
            "filter",
            "limit",
            "locale",
            "offset",
            "order",
            "predicates",
            "referencesId",
            "sortBy",
            "sortOrder"
        ]
    );
}

#[tokio::test]
async fn typed_query_filters_published_references_and_pages_within_locale() {
    let schema = create_test_schema().await;
    let term = schema
        .execute(
            r#"
        mutation { createDocument(publish: true, type: "categories", data: {name: "Botany"}) { id } }
    "#,
        )
        .await
        .into_result()
        .unwrap()
        .data
        .into_json()
        .unwrap();
    let term_id = term["createDocument"]["id"].as_str().unwrap();
    let mut tied_ids = Vec::new();
    for (title, locale, views, publish, contains_term) in [
        ("other locale", "en", 90, true, true),
        ("unpublished", "pl", 80, false, true),
        ("other category", "pl", 70, true, false),
        ("first by views", "pl", 60, true, true),
        ("one tie", "pl", 50, true, true),
        ("other tie", "pl", 50, true, true),
    ] {
        let categories = if contains_term {
            vec![term_id]
        } else {
            Vec::new()
        };
        let request = Request::new(r#"
            mutation ($locale: String!, $publish: Boolean!, $data: JSON!) {
                createDocument(type: "articles", locale: $locale, publish: $publish, data: $data) { id }
            }
        "#).variables(Variables::from_json(serde_json::json!({
            "locale": locale,
            "publish": publish,
            "data": {"title": title, "views": views, "categories": categories}
        })));
        let data = schema
            .execute(request)
            .await
            .into_result()
            .unwrap()
            .data
            .into_json()
            .unwrap();
        if views == 50 {
            tied_ids.push(data["createDocument"]["id"].as_str().unwrap().to_owned());
        }
    }
    tied_ids.sort_unstable();
    let request = Request::new(
        r#"
        query ($term: JSON!) {
            first: listDocuments(type: "articles", options: {
                predicates: [{field: "categories", operator: CONTAINS, value: $term}]
                locale: "pl", order: {field: "views", direction: DESC}, limit: 1
            }) { data }
            next: listDocuments(type: "articles", options: {
                predicates: [
                    {field: "categories", operator: CONTAINS, value: $term}
                    {field: "views", operator: EQUAL, value: 50}
                ]
                locale: "pl", order: {field: "views", direction: DESC}, offset: 1, limit: 1
            }) { id }
        }
    "#,
    )
    .variables(Variables::from_json(serde_json::json!({"term": term_id})));
    let data = schema
        .execute(request)
        .await
        .into_result()
        .unwrap()
        .data
        .into_json()
        .unwrap();
    assert_eq!(data["first"][0]["data"]["title"], "first by views");
    assert_eq!(data["next"], serde_json::json!([{"id": tied_ids[1]}]));
}

#[tokio::test]
async fn typed_query_rejects_unknown_fields_and_invalid_operands() {
    let schema = create_test_schema().await;
    for (options, expected) in [
        (
            r#"{predicates: [{field: "missing", operator: EQUAL, value: true}]}"#,
            "predicate field 'missing'",
        ),
        (
            r#"{predicates: [{field: "views", operator: EQUAL, value: "50"}]}"#,
            "EQUAL requires",
        ),
        (
            r#"{predicates: [{field: "title", operator: CONTAINS, value: "fern"}]}"#,
            "CONTAINS requires",
        ),
        (
            r#"{order: {field: "missing", direction: ASC}}"#,
            "sort field 'missing'",
        ),
        (
            r#"{order: {field: "views", direction: ASC}, sortBy: "views"}"#,
            "order cannot be combined",
        ),
    ] {
        let response = schema
            .execute(format!(
                "{{ listDocuments(type: \"articles\", options: {options}) {{ id }} }}"
            ))
            .await;
        assert_eq!(response.errors.len(), 1);
        assert!(
            response.errors[0].message.contains(expected),
            "{:?}",
            response.errors
        );
    }
}

#[tokio::test]
async fn taxonomy_parents_are_optional_and_reject_cycles_across_active_revisions() {
    use serde_json::json;

    let schema = create_test_schema().await;
    let records = schema.execute(r#"
        mutation {
            a: createDocument(publish: true, type: "categories", data: {name: "A"}) { id data }
            b: createDocument(publish: true, type: "categories", data: {name: "B"}) { id data }
            flat: createDocument(publish: true, type: "labels", data: {name: "General", parent: "ordinary text"}) { id data }
        }
    "#).await.into_result().unwrap().data.into_json().unwrap();
    let a = records["a"]["id"].as_str().unwrap();
    let b = records["b"]["id"].as_str().unwrap();
    let flat = records["flat"]["id"].as_str().unwrap();
    assert_eq!(records["flat"]["data"]["parent"], "ordinary text");
    assert!(records["a"]["data"].get("parent").is_none());

    let update = |id: &str, data: serde_json::Value, publish: bool| {
        Request::new(
            r#"
        mutation ($id: String!, $data: JSON!, $publish: Boolean!) {
            updateDocument(id: $id, data: $data, publish: $publish) { data }
        }
    "#,
        )
        .variables(Variables::from_json(
            json!({"id": id, "data": data, "publish": publish}),
        ))
    };
    for (parent, expected) in [(a, "cycle"), (flat, "missing or not a 'categories' record")] {
        let response = schema
            .execute(update(a, json!({"name": "A", "parent": parent}), false))
            .await;
        assert_eq!(response.errors.len(), 1);
        assert!(
            response.errors[0].message.contains(expected),
            "{:?}",
            response.errors
        );
    }

    schema
        .execute(update(b, json!({"name": "B", "parent": a}), true))
        .await
        .into_result()
        .unwrap();
    schema
        .execute(update(b, json!({"name": "B"}), false))
        .await
        .into_result()
        .unwrap();
    for publish in [false, true] {
        let response = schema
            .execute(update(a, json!({"name": "A", "parent": b}), publish))
            .await;
        assert_eq!(response.errors.len(), 1);
        assert!(response.errors[0].message.contains("cycle"));
    }

    schema
        .execute(update(b, json!({"name": "B", "parent": null}), true))
        .await
        .into_result()
        .unwrap();
    let updated = schema
        .execute(update(a, json!({"name": "A", "parent": b}), true))
        .await
        .into_result()
        .unwrap()
        .data
        .into_json()
        .unwrap();
    assert_eq!(updated["updateDocument"]["data"]["parent"], b);
}

#[tokio::test]
async fn filtered_choices_keep_ids_and_check_eligibility_on_save_and_publish() {
    use serde_json::json;

    let schema = create_test_schema().await;
    let reviewers = schema
        .execute(
            r#"
        mutation {
            active: createDocument(publish: true, type: "reviewers", data: {name: "Ada", active: true}) { id }
            inactive: createDocument(publish: true, type: "reviewers", data: {name: "Grace", active: false}) { id }
        }
    "#,
        )
        .await
        .into_result()
        .unwrap()
        .data
        .into_json()
        .unwrap();
    let active = &reviewers["active"]["id"];
    let inactive = &reviewers["inactive"]["id"];
    let create = |reviewer: &serde_json::Value| {
        Request::new(
            r#"
        mutation ($data: JSON!) {
            createDocument(type: "articles", publish: false, data: $data) { id data }
        }
    "#,
        )
        .variables(Variables::from_json(
            json!({"data": {"title": "Field notes", "reviewer": reviewer}}),
        ))
    };
    let rejected = schema.execute(create(inactive)).await;
    assert!(rejected.errors[0].message.contains("target filter"));
    let source = schema
        .execute(create(active))
        .await
        .into_result()
        .unwrap()
        .data
        .into_json()
        .unwrap();
    assert_eq!(&source["createDocument"]["data"]["reviewer"], active);
    let source_id = &source["createDocument"]["id"];

    let update = |id: &serde_json::Value, data: serde_json::Value| {
        Request::new(r#"
        mutation ($id: String!, $data: JSON!) { updateDocument(id: $id, data: $data, publish: false) { id } }
    "#).variables(Variables::from_json(json!({"id": id, "data": data})))
    };
    let rejected = schema
        .execute(update(
            source_id,
            json!({"title": "Wrong choice", "reviewer": inactive}),
        ))
        .await;
    assert!(rejected.errors[0].message.contains("target filter"));

    let publish = || {
        Request::new(
            r#"
        mutation ($id: String!) { publishDocument(id: $id) }
    "#,
        )
        .variables(Variables::from_json(json!({"id": source_id})))
    };
    schema
        .execute(update(
            active,
            json!({"name": "Ada, renamed", "active": true}),
        ))
        .await
        .into_result()
        .unwrap();
    schema.execute(publish()).await.into_result().unwrap();
    schema
        .execute(update(
            active,
            json!({"name": "Ada, renamed", "active": false}),
        ))
        .await
        .into_result()
        .unwrap();
    let rejected = schema.execute(publish()).await;
    assert!(rejected.errors[0].message.contains("target filter"));

    let published = schema
        .execute(
            Request::new(
                r#"
        query ($id: String!) { getDocument(id: $id) { data } }
    "#,
            )
            .variables(Variables::from_json(json!({"id": source_id}))),
        )
        .await
        .into_result()
        .unwrap()
        .data
        .into_json()
        .unwrap();
    assert_eq!(&published["getDocument"]["data"]["reviewer"], active);
}

#[tokio::test]
async fn taxonomy_assignments_validate_vocabulary_and_preserve_configured_cardinality() {
    use serde_json::json;

    let schema = create_test_schema().await;
    let terms = schema
        .execute(
            r#"
        mutation {
            category: createDocument(publish: true, type: "categories", data: {name: "Botany"}) { id }
            label: createDocument(publish: true, type: "labels", data: {name: "Recommended"}) { id }
        }
    "#,
        )
        .await
        .into_result()
        .unwrap()
        .data
        .into_json()
        .unwrap();
    let category = &terms["category"]["id"];
    let label = &terms["label"]["id"];
    let create = |data: serde_json::Value| {
        Request::new(
            r#"
        mutation ($data: JSON!) { createDocument(publish: true, type: "articles", data: $data) { data } }
    "#,
        )
        .variables(Variables::from_json(json!({"data": data})))
    };
    for (data, error) in [
        (
            json!({"title": "Wrong vocabulary", "categories": [label]}),
            "not a 'categories' record",
        ),
        (
            json!({"title": "Expected a list", "categories": category}),
            "array",
        ),
        (
            json!({"title": "Expected one label", "labels": [label]}),
            "string",
        ),
    ] {
        let response = schema.execute(create(data)).await;
        assert_eq!(response.errors.len(), 1);
        assert!(
            response.errors[0].message.contains(error),
            "{:?}",
            response.errors
        );
    }
    let result = schema
        .execute(create(json!({
            "title": "Correct assignments", "categories": [category], "labels": label
        })))
        .await
        .into_result()
        .unwrap()
        .data
        .into_json()
        .unwrap();
    assert_eq!(
        result["createDocument"]["data"]["categories"],
        json!([category])
    );
    assert_eq!(&result["createDocument"]["data"]["labels"], label);
}

#[tokio::test]
async fn inverse_query_pages_published_references_once_and_uses_published_snapshots() {
    use serde_json::json;

    let schema = create_test_schema().await;
    let term = schema
        .execute(
            r#"
        mutation {
            createDocument(type: "categories", publish: false, data: {name: "Botany"}) { id }
        }
    "#,
        )
        .await
        .into_result()
        .unwrap()
        .data
        .into_json()
        .unwrap();
    let term_id = term["createDocument"]["id"].as_str().unwrap();
    let nested = json!([{"type": "quote", "data": {"content": "Fern", "category": term_id}}]);
    for (publish, data) in [
        (true, json!({"title": "B: nested", "body_blocks": nested})),
        (true, json!({"title": "C: list", "categories": [term_id]})),
        (true, json!({"title": "D: text only", "summary": term_id})),
        (
            false,
            json!({"title": "Draft", "primary_category": term_id}),
        ),
    ] {
        schema
            .execute(
                Request::new(
                    r#"
            mutation ($publish: Boolean!, $data: JSON!) {
                createDocument(type: "articles", publish: $publish, data: $data) { id }
            }
        "#,
                )
                .variables(Variables::from_json(
                    json!({"publish": publish, "data": data}),
                )),
            )
            .await
            .into_result()
            .unwrap();
    }
    let repeated = schema
        .execute(
            Request::new(
                r#"
        mutation ($data: JSON!) { createDocument(publish: true, type: "articles", data: $data) { id } }
    "#,
            )
            .variables(Variables::from_json(json!({"data": {
                "title": "A: repeated", "primary_category": term_id, "categories": [term_id]
            }}))),
        )
        .await
        .into_result()
        .unwrap()
        .data
        .into_json()
        .unwrap();
    let repeated_id = repeated["createDocument"]["id"].as_str().unwrap();

    let list = |id: &str| {
        Request::new(
            r#"
        query ($id: String!) {
            all: listDocuments(type: "articles", options: {
                referencesId: $id, order: {field: "title", direction: ASC}
            }) { data }
            next: listDocuments(type: "articles", options: {
                referencesId: $id, order: {field: "title", direction: ASC}, offset: 1, limit: 1
            }) { data }
        }
    "#,
        )
        .variables(Variables::from_json(json!({"id": id})))
    };
    for id in [term_id, "missing"] {
        let data = schema
            .execute(list(id))
            .await
            .into_result()
            .unwrap()
            .data
            .into_json()
            .unwrap();
        assert_eq!(data, json!({"all": [], "next": []}));
    }

    let publish = |id: &str| {
        Request::new(
            r#"
        mutation ($id: String!) { publishDocument(id: $id) }
    "#,
        )
        .variables(Variables::from_json(json!({"id": id})))
    };
    schema
        .execute(publish(term_id))
        .await
        .into_result()
        .unwrap();

    // A draft removing the reference does not change the public query yet.
    schema
        .execute(
            Request::new(
                r#"
        mutation ($id: String!) {
            updateDocument(id: $id, publish: false, data: {title: "A: repeated", primary_category: null, categories: []}) { id }
        }
    "#,
            )
            .variables(Variables::from_json(json!({"id": repeated_id}))),
        )
        .await
        .into_result()
        .unwrap();

    let data = schema
        .execute(list(term_id))
        .await
        .into_result()
        .unwrap()
        .data
        .into_json()
        .unwrap();
    let titles: Vec<_> = data["all"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| record["data"]["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["A: repeated", "B: nested", "C: list"]);
    assert_eq!(data["next"][0]["data"]["title"], "B: nested");
    assert_eq!(data["next"].as_array().unwrap().len(), 1);

    schema
        .execute(publish(repeated_id))
        .await
        .into_result()
        .unwrap();
    let data = schema
        .execute(list(term_id))
        .await
        .into_result()
        .unwrap()
        .data
        .into_json()
        .unwrap();
    let titles: Vec<_> = data["all"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| record["data"]["title"].as_str().unwrap())
        .collect();
    assert_eq!(titles, ["B: nested", "C: list"]);
    assert_eq!(data["next"][0]["data"]["title"], "C: list");
}

#[tokio::test]
async fn test_graphql_relations() {
    // Create schema with authors and articles with relation
    let yaml = r#"
collections:
  authors:
    name: Authors
    singular_name: Author
    fields:
      name:
        type: text
        required: true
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
        required: true
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repo = SqliteRepository::connect(":memory:").await.unwrap();
    let repo: Arc<dyn Repository> = Arc::new(repo);
    let service = Arc::new(ContentService::new(Arc::clone(&registry), repo));

    let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(registry)
        .data(service)
        .data(MutationAccess(true))
        .finish();

    // Create author
    let create_author = r#"mutation { createDocument(publish: true, type: "authors", data: {name: "John Doe"}) { id } }"#;
    let response = schema.execute(Request::new(create_author)).await;
    let data = response.data.into_json().unwrap();
    let author_id = data["createDocument"]["id"].as_str().unwrap();

    // Create article with valid reference
    let create_article = format!(
        r#"mutation {{ createDocument(publish: true, type: "articles", data: {{title: "Test", author: "{}"}}) {{ id data }} }}"#,
        author_id
    );
    let response = schema.execute(Request::new(create_article)).await;
    assert!(response.errors.is_empty());

    // Try to create article with invalid reference
    let create_invalid = r#"mutation { createDocument(publish: true, type: "articles", data: {title: "Test", author: "999"}) { id } }"#;
    let response = schema.execute(Request::new(create_invalid)).await;
    assert!(!response.errors.is_empty());
    let error_msg = response.errors[0].message.to_lowercase();
    assert!(error_msg.contains("not found") || error_msg.contains("reference"));
}

#[tokio::test]
async fn test_graphql_multiple_relations() {
    // Schema with tags (multiple relation)
    let yaml = r#"
collections:
  tags:
    name: Tags
    singular_name: Tag
    fields:
      name:
        type: text
        required: true
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
      tags:
        type: relation
        to: tags
        multiple: true
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repo = SqliteRepository::connect(":memory:").await.unwrap();
    let repo: Arc<dyn Repository> = Arc::new(repo);
    let service = Arc::new(ContentService::new(Arc::clone(&registry), repo));

    let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(registry)
        .data(service)
        .data(MutationAccess(true))
        .finish();

    // Create tags
    let tag1 = schema
        .execute(Request::new(
            r#"mutation { createDocument(publish: true, type: "tags", data: {name: "Rust"}) { id } }"#,
        ))
        .await;
    let tag1_id = tag1.data.into_json().unwrap()["createDocument"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let tag2 = schema
        .execute(Request::new(
            r#"mutation { createDocument(publish: true, type: "tags", data: {name: "GraphQL"}) { id } }"#,
        ))
        .await;
    let tag2_id = tag2.data.into_json().unwrap()["createDocument"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Create article with multiple tags
    let create_article = format!(
        r#"mutation {{ createDocument(publish: true, type: "articles", data: {{title: "Test", tags: ["{}", "{}"]}}) {{ id }} }}"#,
        tag1_id, tag2_id
    );
    let response = schema.execute(Request::new(create_article)).await;
    assert!(response.errors.is_empty());

    // Try with one invalid tag
    let create_invalid = format!(
        r#"mutation {{ createDocument(publish: true, type: "articles", data: {{title: "Test", tags: ["{}", "999"]}}) {{ id }} }}"#,
        tag1_id
    );
    let response = schema.execute(Request::new(create_invalid)).await;
    assert!(!response.errors.is_empty());
}

#[tokio::test]
async fn test_graphql_filter() {
    let schema = create_test_schema().await;

    // Create test documents
    for i in 1..=5 {
        let query = format!(
            r#"mutation {{ createDocument(publish: true, type: "articles", data: {{title: "Article {}", published: {}, views: {}}}) {{ id }} }}"#,
            i,
            i % 2 == 0,
            i * 10
        );
        schema.execute(Request::new(query)).await;
    }

    // Filter by published=true
    let filter_query_with_vars = r#"query($filter: String) { listDocuments(type: "articles", options: {filter: $filter}) { data } }"#;
    let mut request = Request::new(filter_query_with_vars);
    request = request.variables(Variables::from_json(serde_json::json!({
        "filter": r#"{"published":true}"#
    })));
    let response = schema.execute(request).await;
    if !response.errors.is_empty() {
        panic!("GraphQL errors: {:?}", response.errors);
    }
    let data = response.data.into_json().unwrap();
    let docs = data["listDocuments"].as_array().unwrap();

    // Should have 2 docs (articles 2 and 4)
    assert_eq!(docs.len(), 2);
    for doc in docs {
        assert_eq!(doc["data"]["published"], true);
    }
}

#[tokio::test]
async fn test_graphql_sort() {
    let schema = create_test_schema().await;

    // Create test documents with different views
    for i in [30, 10, 20].iter() {
        let query = format!(
            r#"mutation {{ createDocument(publish: true, type: "articles", data: {{title: "Article", published: false, views: {}}}) {{ id }} }}"#,
            i
        );
        schema.execute(Request::new(query)).await;
    }

    // Sort by views ascending
    let sort_query = r#"query { listDocuments(type: "articles", options: {sortBy: "views", sortOrder: "asc"}) { data } }"#;
    let response = schema.execute(Request::new(sort_query)).await;
    let data = response.data.into_json().unwrap();
    let docs = data["listDocuments"].as_array().unwrap();

    assert_eq!(docs.len(), 3);
    assert_eq!(docs[0]["data"]["views"], 10);
    assert_eq!(docs[1]["data"]["views"], 20);
    assert_eq!(docs[2]["data"]["views"], 30);
}

#[tokio::test]
async fn test_graphql_filter_and_sort() {
    let schema = create_test_schema().await;

    // Create mixed documents
    for (title, published, views) in [
        ("A", true, 30),
        ("B", false, 20),
        ("C", true, 10),
        ("D", false, 40),
    ] {
        let query = format!(
            r#"mutation {{ createDocument(publish: true, type: "articles", data: {{title: "{}", published: {}, views: {}}}) {{ id }} }}"#,
            title, published, views
        );
        schema.execute(Request::new(query)).await;
    }

    // Filter published=true AND sort by views desc
    let query = r#"query($filter: String) { listDocuments(type: "articles", options: {filter: $filter, sortBy: "views", sortOrder: "desc"}) { data } }"#;
    let request = Request::new(query).variables(Variables::from_json(serde_json::json!({
        "filter": r#"{"published":true}"#
    })));
    let response = schema.execute(request).await;
    if !response.errors.is_empty() {
        panic!("GraphQL errors: {:?}", response.errors);
    }
    let data = response.data.into_json().unwrap();
    let docs = data["listDocuments"].as_array().unwrap();

    // Should have 2 published docs, sorted by views descending
    assert_eq!(docs.len(), 2);
    assert_eq!(docs[0]["data"]["views"], 30); // A
    assert_eq!(docs[1]["data"]["views"], 10); // C
}

#[tokio::test]
async fn localized_document_is_found_past_the_first_page_of_a_type() {
    let schema = create_test_schema().await;
    let create = |args: String| {
        let schema = &schema;
        async move {
            let mutation = format!(
                r#"mutation {{ createDocument(publish: true, type: "articles", {args}) {{ id }} }}"#
            );
            let response = schema.execute(Request::new(mutation)).await;
            assert!(response.errors.is_empty(), "{:?}", response.errors);
            response.data.into_json().unwrap()["createDocument"]["id"]
                .as_str()
                .unwrap()
                .to_string()
        }
    };
    // Ids follow creation order or are random; sixty bases, each translated, leave no
    // arrangement in which every translation is among the first fifty records.
    let mut bases = Vec::new();
    for n in 0..60 {
        bases.push(create(format!(r#"data: {{title: "Base {n}"}}"#)).await);
    }
    for (n, base) in bases.iter().enumerate() {
        create(format!(
            r#"data: {{title: "PL {n}"}}, locale: "pl", baseId: "{base}""#
        ))
        .await;
    }
    for (n, base) in bases.iter().enumerate() {
        let query =
            format!(r#"{{ getLocalizedDocument(baseId: "{base}", locale: "pl") {{ data }} }}"#);
        let data = schema
            .execute(Request::new(query))
            .await
            .data
            .into_json()
            .unwrap();
        assert_eq!(
            data["getLocalizedDocument"]["data"]["title"],
            format!("PL {n}")
        );
    }
}

/// Translations saved in the admin or over REST belong to the record itself, not to a linked one.
#[tokio::test]
async fn localized_document_returns_a_translation_of_the_record_itself() {
    let registry = Arc::new(
        Registry::from_yaml(
            r"
locales: {default: en, supported: [en, pl, de]}
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation: {mode: fields, fallback: none, public_fallback: none}
    fields:
      title: {type: text, required: true, localized: true}
  pages:
    name: Pages
    singular_name: Page
    localisation: {mode: document, fallback: none, public_fallback: none}
    fields:
      title: {type: text, required: true, localized: true}
",
        )
        .unwrap(),
    );
    let repository: Arc<dyn Repository> =
        Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repository),
    ));
    let article = service
        .create_draft("articles", serde_json::json!({"title": "Hello"}))
        .await
        .unwrap();
    service.publish(&article.id).await.unwrap();
    let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(registry)
        .data(Arc::clone(&service))
        .finish();
    let title = |id: &str, locale: &str| {
        let query =
            format!(r#"{{ getLocalizedDocument(baseId: "{id}", locale: "{locale}") {{ data }} }}"#);
        let schema = &schema;
        async move {
            let response = schema.execute(Request::new(query)).await;
            assert!(response.errors.is_empty(), "{:?}", response.errors);
            let data = response.data.into_json().unwrap();
            data["getLocalizedDocument"]["data"]["title"].clone()
        }
    };
    let polish = serde_json::json!({"title": "Cześć"});
    service
        .save_translation(&article.id, "pl", polish)
        .await
        .unwrap();
    assert_eq!(
        title(&article.id, "pl").await,
        "Hello",
        "a draft is not public"
    );
    service
        .publish_translation(&article.id, "pl")
        .await
        .unwrap();
    assert_eq!(title(&article.id, "pl").await, "Cześć");
    assert_eq!(title(&article.id, "de").await, "Hello", "no translation");
    assert_eq!(
        title(&article.id, "fr").await,
        "Hello",
        "not a configured language"
    );

    // In document mode a translation may be public without the default edition.
    let page = service
        .create_draft("pages", serde_json::json!({"title": "Hello"}))
        .await
        .unwrap();
    service
        .save_translation(&page.id, "pl", serde_json::json!({"title": "Cześć"}))
        .await
        .unwrap();
    service.publish_translation(&page.id, "pl").await.unwrap();
    assert_eq!(title(&page.id, "pl").await, "Cześć");
    assert!(title(&page.id, "de").await.is_null());
}

#[tokio::test]
async fn test_graphql_localization() {
    let schema = create_test_schema().await;

    // Create base document (no locale)
    let create_base = r#"mutation { createDocument(publish: true, type: "articles", data: {title: "Hello", published: true, views: 0}) { id locale baseId } }"#;
    let response = schema.execute(Request::new(create_base)).await;
    let data = response.data.into_json().unwrap();
    let base_id = data["createDocument"]["id"].as_str().unwrap().to_string();
    assert!(data["createDocument"]["locale"].is_null());
    assert!(data["createDocument"]["baseId"].is_null());

    // Create translation
    let create_pl = format!(
        r#"mutation {{ createDocument(publish: true, type: "articles", data: {{title: "Cześć", published: true, views: 0}}, locale: "pl", baseId: "{}") {{ id locale baseId }} }}"#,
        base_id
    );
    let response = schema.execute(Request::new(create_pl)).await;
    let data = response.data.into_json().unwrap();
    let pl_id = data["createDocument"]["id"].as_str().unwrap();
    assert_eq!(data["createDocument"]["locale"], "pl");
    assert_eq!(data["createDocument"]["baseId"], base_id);

    // Query for Polish translation using getLocalizedDocument
    let query_pl = format!(
        r#"query {{ getLocalizedDocument(baseId: "{}", locale: "pl") {{ id locale data }} }}"#,
        base_id
    );
    let response = schema.execute(Request::new(query_pl)).await;
    let data = response.data.into_json().unwrap();
    assert_eq!(data["getLocalizedDocument"]["id"], pl_id);
    assert_eq!(data["getLocalizedDocument"]["locale"], "pl");
    assert_eq!(data["getLocalizedDocument"]["data"]["title"], "Cześć");

    // Query for non-existent locale - should fallback to base
    let query_de = format!(
        r#"query {{ getLocalizedDocument(baseId: "{}", locale: "de") {{ id locale data }} }}"#,
        base_id
    );
    let response = schema.execute(Request::new(query_de)).await;
    let data = response.data.into_json().unwrap();
    assert_eq!(data["getLocalizedDocument"]["id"], base_id);
    assert_eq!(data["getLocalizedDocument"]["data"]["title"], "Hello");

    // List with locale filter
    let list_pl = r#"query {
        listDocuments(type: "articles", options: {locale: "pl", sortBy: "title", sortOrder: "desc", limit: 1}) { id locale }
    }"#;
    let response = schema.execute(Request::new(list_pl)).await;
    let data = response.data.into_json().unwrap();
    let docs = data["listDocuments"].as_array().unwrap();
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0]["locale"], "pl");
}

#[tokio::test]
async fn rich_text_keeps_its_structure_and_rejects_malformed_documents_through_graphql() {
    let schema = create_test_schema().await;
    let document = r#"{type: "doc", content: [{type: "paragraph", content: [{type: "text", text: "Zażółć", marks: [{type: "bold"}]}]}]}"#;
    let response = schema
        .execute(format!(
            r#"mutation {{ createDocument(type: "articles", publish: true, data: {{title: "Rich", body: {document}}}) {{ id data }} }}"#
        ))
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let created = response.data.into_json().unwrap();
    let id = created["createDocument"]["id"].as_str().unwrap();
    let body = &created["createDocument"]["data"]["body"];
    assert_eq!(body["content"][0]["content"][0]["text"], "Zażółć");

    let response = schema
        .execute(format!(r#"{{ getDocument(id: "{id}") {{ data }} }}"#))
        .await;
    assert_eq!(
        response.data.into_json().unwrap()["getDocument"]["data"]["body"],
        *body
    );

    for bad in [
        r#""<p>raw</p>""#,
        r#"{type: "doc", content: [{type: "image"}]}"#,
        r#"{type: "doc", content: [{type: "paragraph", content: [{type: "text", text: "x", marks: [{type: "link", attrs: {href: "javascript:alert(1)"}}]}]}]}"#,
    ] {
        let response = schema
            .execute(format!(
                r#"query {{ validateDocument(type: "articles", data: {{title: "Rich", body: {bad}}}) {{ valid errors {{ path }} }} }}"#
            ))
            .await;
        let data = response.data.into_json().unwrap();
        assert_eq!(data["validateDocument"]["valid"], false, "{bad}");
        assert!(data["validateDocument"]["errors"][0]["path"]
            .as_str()
            .unwrap()
            .starts_with("body"));
    }
}

#[tokio::test]
async fn table_fields_keep_their_cells_and_enforce_the_field_rules_through_graphql() {
    let schema = create_test_schema().await;
    let row = |header: &str, cell: &str| {
        format!(
            r#"{{type: "tableRow", content: [{{type: "tableHeader", content: [{{type: "paragraph", content: [{{type: "text", text: "{header}"}}]}}]}}, {{type: "tableCell", content: [{cell}]}}]}}"#
        )
    };
    let text = r#"{type: "paragraph", content: [{type: "text", text: "10 zł", marks: [{type: "link", attrs: {href: "/fares"}}]}]}"#;
    let table = format!(r#"{{type: "table", content: [{}]}}"#, row("Adult", text));
    let response = schema
        .execute(format!(
            r#"mutation {{ createDocument(type: "articles", publish: true, data: {{title: "Fares", prices: {table}}}) {{ id data }} }}"#
        ))
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let created = response.data.into_json().unwrap();
    let id = created["createDocument"]["id"].as_str().unwrap();
    let prices = &created["createDocument"]["data"]["prices"];
    assert_eq!(
        prices["content"][0]["content"][1]["content"][0]["content"][0]["text"],
        "10 zł"
    );
    let response = schema
        .execute(format!(r#"{{ getDocument(id: "{id}") {{ data }} }}"#))
        .await;
    assert_eq!(
        response.data.into_json().unwrap()["getDocument"]["data"]["prices"],
        *prices
    );

    let image = r#"{type: "image", attrs: {media: "m1"}}"#;
    for (bad, message) in [
        (
            format!(
                r#"{{type: "table", content: [{0}, {0}, {0}]}}"#,
                row("A", text)
            ),
            "rows",
        ),
        (
            format!(
                r#"{{type: "table", attrs: {{caption: "C"}}, content: [{}]}}"#,
                row("A", text)
            ),
            "caption",
        ),
        (
            format!(r#"{{type: "table", content: [{}]}}"#, row("A", image)),
            "image",
        ),
        (
            format!(
                r#"{{type: "table", content: [{}]}}"#,
                row("A", text).replacen("tableHeader", "tableCell", 1)
            ),
            "header",
        ),
        (
            format!(r#"{{type: "doc", content: [{}]}}"#, row("A", text)),
            "node",
        ),
    ] {
        let response = schema
            .execute(format!(
                r#"query {{ validateDocument(type: "articles", data: {{title: "Fares", prices: {bad}}}) {{ valid errors {{ path message }} }} }}"#
            ))
            .await;
        let data = response.data.into_json().unwrap();
        let result = &data["validateDocument"];
        assert_eq!(result["valid"], false, "{bad}");
        assert!(
            result["errors"][0]["path"]
                .as_str()
                .unwrap()
                .starts_with("prices"),
            "{result}"
        );
        assert!(
            result["errors"][0]["message"]
                .as_str()
                .unwrap()
                .contains(message),
            "{result}"
        );
    }
}

#[tokio::test]
async fn table_grid_expands_merged_cells_and_rejects_overlaps() {
    let schema = create_test_schema().await;
    let cell = |text: &str, attrs: &str| {
        format!(
            r#"{{type: "tableCell", {attrs} content: [{{type: "paragraph", content: [{{type: "text", text: "{text}"}}]}}]}}"#
        )
    };
    let table = format!(
        r#"{{type: "table", content: [{{type: "tableRow", content: [{}, {}]}}, {{type: "tableRow", content: [{}]}}]}}"#,
        cell("Tall", r#"attrs: {rowspan: 2},"#),
        cell("b", ""),
        cell("c", ""),
    );
    let response = schema
        .execute(format!(
            "{{ tableGrid(table: {table}) {{ row cell origin header }} }}"
        ))
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    assert_eq!(
        response.data.into_json().unwrap()["tableGrid"],
        serde_json::json!([
            [{"row": 0, "cell": 0, "origin": true, "header": false}, {"row": 0, "cell": 1, "origin": true, "header": false}],
            [{"row": 0, "cell": 0, "origin": false, "header": false}, {"row": 1, "cell": 0, "origin": true, "header": false}]
        ])
    );
    let overlap = format!(
        r#"{{type: "table", content: [{{type: "tableRow", content: [{}, {}]}}, {{type: "tableRow", content: [{}]}}]}}"#,
        cell("a", ""),
        cell("Tall", r#"attrs: {rowspan: 2},"#),
        cell("Wide", r#"attrs: {colspan: 2},"#),
    );
    let response = schema
        .execute(format!("{{ tableGrid(table: {overlap}) {{ row }} }}"))
        .await;
    assert!(
        response.errors[0].message.contains("overlap"),
        "{:?}",
        response.errors
    );

    // Stored documents keep merged cells through a write.
    let response = schema
        .execute(format!(
            r#"mutation {{ createDocument(publish: true, type: "articles", data: {{title: "Merged", body: {{type: "doc", content: [{table}]}}}}) {{ data }} }}"#
        ))
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let data = response.data.into_json().unwrap();
    assert_eq!(
        data["createDocument"]["data"]["body"]["content"][0]["content"][0]["content"][0]["attrs"]
            ["rowspan"],
        2
    );
}

#[tokio::test]
async fn video_fields_normalise_links_and_reject_other_providers_and_markup() {
    let schema = create_test_schema().await;
    let response = schema
        .execute(r#"mutation { createDocument(publish: true, type: "articles", data: {title: "Clip", clip: "https://youtu.be/dQw4w9WgXcQ?si=x"}) { data } }"#)
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    assert_eq!(
        response.data.into_json().unwrap()["createDocument"]["data"]["clip"],
        serde_json::json!({"provider": "youtube", "url": "https://www.youtube.com/watch?v=dQw4w9WgXcQ", "id": "dQw4w9WgXcQ"})
    );
    for (bad, path) in [
        (r#""https://example.com/watch?v=dQw4w9WgXcQ""#, "clip"),
        (
            r#"{provider: "youtube", url: "https://youtu.be/dQw4w9WgXcQ", id: "dQw4w9WgXcQ", html: "<iframe>"}"#,
            "clip.html",
        ),
        (
            r#"{provider: "youtube", url: "https://youtu.be/dQw4w9WgXcQ", id: "dQw4w9WgXcQ", thumbnail: "https://tracker.example/p.gif"}"#,
            "clip.thumbnail",
        ),
    ] {
        let response = schema
            .execute(format!(
                r#"mutation {{ createDocument(publish: true, type: "articles", data: {{title: "Clip", clip: {bad}}}) {{ id }} }}"#
            ))
            .await;
        assert!(
            response
                .errors
                .iter()
                .any(|error| error.message.contains(path)),
            "{bad}: {:?}",
            response.errors
        );
    }
}

#[tokio::test]
async fn read_time_fallbacks_keep_overrides_out_of_storage_until_supplied() {
    use serde_json::json;

    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  guides:
    name: Guides
    singular_name: Guide
    fields:
      title: {type: text, required: true}
      heading: {type: text, fallback: "{title} guide"}
      rank: {type: integer, fallback: views}
      views: {type: integer}
      publication_date: {type: date, fallback: first_published_at}
      slug: {type: slug, uses: title}
"#,
        )
        .unwrap(),
    );
    assert!(schema::validate::validate_registry(&registry).is_ok());
    let repository: Arc<dyn Repository> =
        Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repository),
    ));
    let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(registry)
        .data(Arc::clone(&service))
        .data(MutationAccess(true))
        .finish();
    let execute = |query: String| async {
        let response = schema.execute(query).await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        response.data.into_json().unwrap()
    };

    let draft = execute(
        r#"mutation { createDocument(type: "guides", publish: false,
        data: {title: "Harbour", heading: " ", views: 10, publication_date: null}) {
        id data derivedFields
    } }"#
            .to_string(),
    )
    .await;
    let id = draft["createDocument"]["id"].as_str().unwrap();
    assert_eq!(draft["createDocument"]["data"]["heading"], "Harbour guide");
    assert_eq!(
        draft["createDocument"]["derivedFields"],
        json!(["heading", "rank"])
    );
    let stored = repository.read(id).await.unwrap().unwrap();
    for field in ["heading", "publication_date", "rank"] {
        assert!(stored.data.get(field).is_none());
    }
    assert!(service.publish(id).await.unwrap());
    let result = execute(format!(
        r#"{{ getDocument(id: "{id}") {{ data derivedFields firstPublishedAt }} }}"#
    ))
    .await;
    let doc = &result["getDocument"];
    assert!(doc["status"].is_null(), "public read has no status");
    let timestamp = doc["firstPublishedAt"].as_str().unwrap();
    assert_eq!(doc["data"]["publication_date"], &timestamp[..10]);
    assert_eq!(
        doc["derivedFields"],
        json!(["heading", "publication_date", "rank"])
    );

    execute(
        r#"mutation { createDocument(publish: true, type: "guides", data: {title: "Map", views: 2}) { id } }"#
            .to_string(),
    )
    .await;
    let response = execute(
        r#"{ listDocuments(type: "guides", options: {sortBy: "rank"}) { data } }"#.to_string(),
    )
    .await;
    assert_eq!(response["listDocuments"][0]["data"]["title"], "Map");
    assert_eq!(response["listDocuments"][1]["data"]["title"], "Harbour");
    let response = execute(
        r#"{ listDocuments(type: "guides", options: {filter: "{\"rank\":10}"}) { id } }"#
            .to_string(),
    )
    .await;
    assert_eq!(response["listDocuments"], json!([{"id":id}]));

    let changed = execute(format!(
        r#"mutation {{ updateDocument(id: "{id}", publish: false,
        data: {{title: "New shore", heading: "Manual", views: 5}}) {{ data derivedFields }} }}"#
    ))
    .await;
    assert_eq!(changed["updateDocument"]["data"]["heading"], "Manual");
    assert_eq!(
        changed["updateDocument"]["derivedFields"],
        json!(["publication_date", "rank"])
    );
    assert_eq!(
        repository.read(id).await.unwrap().unwrap().data["heading"],
        "Manual"
    );
    assert!(repository
        .read_published(id)
        .await
        .unwrap()
        .unwrap()
        .data
        .get("heading")
        .is_none());

    let cleared = execute(format!(
        r#"mutation {{ updateDocument(publish: true, id: "{id}",
        data: {{title: "New shore", heading: "", views: 5}}) {{ data derivedFields }} }}"#
    ))
    .await;
    assert_eq!(
        cleared["updateDocument"]["data"]["heading"],
        "New shore guide"
    );
    assert_eq!(cleared["updateDocument"]["data"]["slug"], "harbour");
    let published = repository.read_published(id).await.unwrap().unwrap();
    assert!(published.data.get("heading").is_none());
    let html = service
        .render_composition(
            "{{ record.data.heading }}",
            &published,
            application::RenderMode::Published,
        )
        .await
        .unwrap();
    assert_eq!(html, "New shore guide");
}

#[tokio::test]
async fn seo_resolves_from_the_snapshot_and_persists_only_overrides() {
    use serde_json::json;

    let registry = Arc::new(
        Registry::from_yaml(
            r#"
collections:
  guides:
    name: Guides
    singular_name: Guide
    seo: true
    fields:
      title: {type: text, required: true}
      summary: {type: textarea}
"#,
        )
        .unwrap(),
    );
    assert!(schema::validate::validate_registry(&registry).is_ok());
    let repository: Arc<dyn Repository> =
        Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repository),
    ));
    let graphql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(registry)
        .data(Arc::clone(&service))
        .data(MutationAccess(true))
        .finish();
    let execute = |query: String| async {
        let response = graphql.execute(query).await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        response.data.into_json().unwrap()
    };

    let published = execute(
        r#"mutation { createDocument(publish: true, type: "guides", data: {
        title: "Harbour", summary: "A short editorial summary.",
        seo: {title: "Read about <Gdańsk>", noindex: false, description: " "}
    }) { id data seoOverriddenFields } }"#
            .to_string(),
    )
    .await;
    let document = &published["createDocument"];
    let id = document["id"].as_str().unwrap();
    assert_eq!(document["seoOverriddenFields"], json!(["title", "noindex"]));
    assert_eq!(
        document["data"]["seo"]["description"],
        "A short editorial summary."
    );
    assert_eq!(document["data"]["seo"]["og_title"], "Read about <Gdańsk>");
    assert_eq!(
        document["data"]["seo"]["canonical"],
        format!("/guides/{id}")
    );
    let stored = repository.read_published(id).await.unwrap().unwrap();
    assert_eq!(
        stored.data["seo"],
        json!({"title":"Read about <Gdańsk>","noindex":false})
    );
    let theme = include_str!("../../../themes/default/templates/record.html");
    let page = service
        .render_composition(theme, &stored, application::RenderMode::Published)
        .await
        .unwrap();
    assert!(page.contains("<title>Read about &lt;Gdańsk&gt;</title>"));
    assert!(
        page.contains(&format!(
            "rel=\"canonical\" href=\"&#x2f;guides&#x2f;{id}\""
        )),
        "{page}"
    );

    execute(format!(
        r#"mutation {{ updateDocument(id: "{id}", publish:false, data:
        {{title:"New harbour", summary:"Draft", seo:{{title:"", noindex:null}}}}) {{ id }} }}"#
    ))
    .await;
    assert!(repository
        .read(id)
        .await
        .unwrap()
        .unwrap()
        .data
        .get("seo")
        .is_none());
    let before = execute(format!(
        r#"{{ getDocument(id: "{id}") {{ data seoOverriddenFields }} }}"#
    ))
    .await;
    assert_eq!(
        before["getDocument"]["data"]["seo"]["title"],
        "Read about <Gdańsk>"
    );
    assert!(service.publish(id).await.unwrap());
    let after = execute(format!(
        r#"{{ getDocument(id: "{id}") {{ data seoOverriddenFields }} }}"#
    ))
    .await;
    assert_eq!(after["getDocument"]["data"]["seo"]["title"], "New harbour");
    assert_eq!(after["getDocument"]["seoOverriddenFields"], json!([]));
}

#[tokio::test]
async fn publication_schedule_requires_write_access_and_reports_utc_times() {
    let registry = Arc::new(
        Registry::from_yaml(
            "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      title: {type: text}\n",
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(ContentService::new(Arc::clone(&registry), repo));
    let record = service
        .create_draft("pages", serde_json::json!({"title": "Soon"}))
        .await
        .unwrap();
    let state = service
        .publication(std::slice::from_ref(&record.id))
        .await
        .unwrap()
        .remove(&record.id)
        .unwrap();
    service
        .change_schedule(
            &record.id,
            application::ScheduleChange {
                version: state.schedule.version,
                revision: state.draft_revision,
                publish_at: Some(4_102_444_800),
                unpublish_at: Some(4_102_448_400),
            },
            0,
        )
        .await
        .unwrap();
    let query = format!(
        r#"{{ publicationSchedule(id: "{}") {{ publishAt unpublishAt revision version error }} }}"#,
        record.id
    );
    let schema = |access| {
        Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(Arc::clone(&registry))
            .data(Arc::clone(&service))
            .data(MutationAccess(access))
            .finish()
    };

    let denied = schema(false).execute(query.as_str()).await;
    assert!(denied.errors[0].message.contains("write access"));

    let response = schema(true).execute(query.as_str()).await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let mut schedule = response.data.into_json().unwrap()["publicationSchedule"].clone();
    assert!(schedule["version"]
        .as_str()
        .is_some_and(|version| !version.is_empty()));
    schedule.as_object_mut().unwrap().remove("version");
    assert_eq!(
        schedule,
        serde_json::json!({
            "publishAt": "2100-01-01T00:00:00Z",
            "unpublishAt": "2100-01-01T01:00:00Z",
            "revision": state.draft_revision.to_string(),
            "error": null
        })
    );
    // A scheduled draft is not public yet.
    let public = schema(true)
        .execute(format!(r#"{{ getDocument(id: "{}") {{ id }} }}"#, record.id).as_str())
        .await;
    assert_eq!(
        public.data.into_json().unwrap()["getDocument"],
        serde_json::Value::Null
    );
}

#[tokio::test]
async fn media_records_are_created_by_upload_and_expose_their_url() {
    let registry = Arc::new(
        Registry::from_yaml(
            "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      title: {type: text}\n",
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let root = std::env::temp_dir().join(format!("seder-graphql-media-{}", std::process::id()));
    let service = Arc::new(
        ContentService::new(Arc::clone(&registry), repo)
            .with_media_store(application::media::MediaStore::new(&root, 1024)),
    );
    let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(registry)
        .data(Arc::clone(&service))
        .data(MutationAccess(true))
        .finish();

    let created = schema
        .execute(r#"mutation { createDocument(publish: true, type: "media", data: {title: "x", filename: "x.png", mime: "image/png", bytes: 1}) { id } }"#)
        .await;
    assert!(
        created.errors[0].message.contains("uploading a file"),
        "{:?}",
        created.errors
    );

    let pdf = b"%PDF-1.7\n%test\n";
    let media = service.upload_media("Report.pdf", pdf).await.unwrap();
    let response = schema
        .execute(format!(
            r#"{{ getDocument(id: "{}") {{ mediaUrl data }} }}"#,
            media.id
        ))
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let document = &response.data.into_json().unwrap()["getDocument"];
    assert_eq!(
        document["mediaUrl"],
        format!("/media/{}/original.pdf", media.id)
    );
    assert_eq!(document["data"]["mime"], "application/pdf");
    assert_eq!(document["data"]["bytes"], pdf.len());

    let update = schema
        .execute(format!(
            r#"mutation {{ updateDocument(publish: true, id: "{}", data: {{title: "Annual report", mime: "text/html", bytes: 1}}) {{ data }} }}"#,
            media.id
        ))
        .await;
    assert!(update.errors.is_empty(), "{:?}", update.errors);
    let data = &update.data.into_json().unwrap()["updateDocument"]["data"];
    assert_eq!(data["title"], "Annual report");
    assert_eq!(data["mime"], "application/pdf");
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn asset_fields_keep_ids_in_data_and_resolve_published_assets() {
    let registry = Arc::new(
        Registry::from_yaml(
            "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      title: {type: text}\n      gallery: {type: image, multiple: true}\n",
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let root = std::env::temp_dir().join(format!("seder-graphql-assets-{}", std::process::id()));
    let service = Arc::new(
        ContentService::new(Arc::clone(&registry), repo)
            .with_media_store(application::media::MediaStore::new(&root, 1024)),
    );
    let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(registry)
        .data(Arc::clone(&service))
        .data(MutationAccess(true))
        .finish();
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x03\0\0\0\x02\x08\x06\0\0\0";
    let a = service.upload_media("a.png", png).await.unwrap();
    let b = service.upload_media("b.png", png).await.unwrap();
    let pdf = service.upload_media("c.pdf", b"%PDF-1.7\n").await.unwrap();

    let rejected = schema
        .execute(format!(
            r#"mutation {{ createDocument(publish: true, type: "pages", data: {{title: "x", gallery: ["{}"]}}) {{ id }} }}"#,
            pdf.id
        ))
        .await;
    assert!(
        rejected.errors[0].message.contains("expected an image"),
        "{:?}",
        rejected.errors
    );

    let created = schema
        .execute(format!(
            r#"mutation {{ createDocument(publish: true, type: "pages", data: {{title: "x", gallery: ["{}", "{}"]}}) {{ id }} }}"#,
            b.id, a.id
        ))
        .await;
    assert!(created.errors.is_empty(), "{:?}", created.errors);
    let id = created.data.into_json().unwrap()["createDocument"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let response = schema
        .execute(format!(
            r#"{{ getDocument(id: "{id}") {{ data assets }} }}"#
        ))
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let document = &response.data.into_json().unwrap()["getDocument"];
    assert_eq!(document["data"]["gallery"], serde_json::json!([b.id, a.id]));
    let urls: Vec<_> = document["assets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|asset| asset["url"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(urls.len(), 2);
    assert!(urls.contains(&format!("/media/{}/original.png", a.id)));
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn singleton_reads_only_published_data_and_rejects_duplicate_creation() {
    let yaml = r#"
singletons:
  project_settings:
    name: Project settings
    singular_name: Project settings
    fields:
      name: {type: text, required: true}
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repository: Arc<dyn Repository> =
        Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(ContentService::new(Arc::clone(&registry), repository));
    let graphql = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(registry)
        .data(Arc::clone(&service))
        .data(MutationAccess(true))
        .finish();
    let query = r#"{ getSingleton(type: "project_settings") { id data } }"#;
    let response = graphql.execute(query).await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    assert!(response.data.into_json().unwrap()["getSingleton"].is_null());
    let record = service
        .create_draft("project_settings", serde_json::json!({"name":"Seder"}))
        .await
        .unwrap();
    let response = graphql.execute(query).await;
    assert!(response.data.into_json().unwrap()["getSingleton"].is_null());
    let error = service
        .create_draft("project_settings", serde_json::json!({"name":"Duplicate"}))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("already has a record"));
    service.publish(&record.id).await.unwrap();
    let response = graphql.execute(query).await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    assert_eq!(
        response.data.into_json().unwrap()["getSingleton"]["data"]["name"],
        "Seder"
    );
    service
        .update_draft(&record.id, serde_json::json!({"name":"New draft"}))
        .await
        .unwrap();
    let response = graphql.execute(query).await;
    assert_eq!(
        response.data.into_json().unwrap()["getSingleton"]["data"]["name"],
        "Seder"
    );
    assert!(!graphql
        .execute(r#"{ getSingleton(type:"unknown") { id } }"#)
        .await
        .errors
        .is_empty());
}

#[tokio::test]
async fn set_publication_schedule_applies_versioned_changes_and_clears() {
    let registry = Arc::new(
        Registry::from_yaml(
            "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      title: {type: text}\n",
        )
        .unwrap(),
    );
    let repo: Arc<dyn Repository> = Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(ContentService::new(Arc::clone(&registry), repo));
    let record = service
        .create_draft("pages", serde_json::json!({"title": "Later"}))
        .await
        .unwrap();
    let schema = |access| {
        Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(Arc::clone(&registry))
            .data(Arc::clone(&service))
            .data(MutationAccess(access))
            .finish()
    };
    let state = service
        .publication(std::slice::from_ref(&record.id))
        .await
        .unwrap()
        .remove(&record.id)
        .unwrap();
    let revision = state.draft_revision.to_string();
    let version = state.schedule.version.to_string();
    let set = |publish_at: &str| {
        format!(
            r#"mutation {{ setPublicationSchedule(id: "{}", input: {{ revision: "{revision}", version: "{version}", publishAt: {publish_at}, unpublishAt: null }}) {{ publishAt version }} }}"#,
            record.id
        )
    };

    let denied = schema(false)
        .execute(set("\"2100-01-01T00:00:00Z\"").as_str())
        .await;
    assert!(denied.errors[0].message.contains("write access"));

    let scheduled = schema(true)
        .execute(set("\"2100-01-01T00:00:00Z\"").as_str())
        .await;
    assert!(scheduled.errors.is_empty(), "{:?}", scheduled.errors);
    let scheduled = scheduled.data.into_json().unwrap()["setPublicationSchedule"].clone();
    assert_eq!(scheduled["publishAt"], "2100-01-01T00:00:00Z");
    let next_version = scheduled["version"].as_str().unwrap().to_string();
    assert_ne!(next_version, version);

    let stale = schema(true).execute(set("null").as_str()).await;
    assert!(
        stale.errors[0].message.contains("changed"),
        "{:?}",
        stale.errors
    );

    let malformed = schema(true)
        .execute(
            format!(
                r#"mutation {{ setPublicationSchedule(id: "{}", input: {{ revision: "{revision}", version: "{next_version}", publishAt: "tomorrow" }}) {{ publishAt }} }}"#,
                record.id
            )
            .as_str(),
        )
        .await;
    assert!(malformed.errors[0].message.contains("RFC 3339"));

    let cleared = schema(true)
        .execute(
            format!(
                r#"mutation {{ setPublicationSchedule(id: "{}", input: {{ revision: "{revision}", version: "{next_version}" }}) {{ publishAt unpublishAt }} }}"#,
                record.id
            )
            .as_str(),
        )
        .await;
    assert!(cleared.errors.is_empty(), "{:?}", cleared.errors);
    assert_eq!(
        cleared.data.into_json().unwrap()["setPublicationSchedule"],
        serde_json::json!({"publishAt": null, "unpublishAt": null})
    );
}

#[tokio::test]
async fn publish_document_refuses_a_stale_expected_revision() {
    let schema = create_test_schema().await;
    let created = schema
        .execute(
            r#"mutation { createDocument(type: "articles", publish: false, data: {title: "Draft"}) { id revision } }"#,
        )
        .await
        .into_result()
        .unwrap()
        .data
        .into_json()
        .unwrap();
    let id = created["createDocument"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let read_revision = created["createDocument"]["revision"].as_i64().unwrap();
    // A save after the read moves the draft on.
    let saved = schema
        .execute(
            Request::new("mutation ($id: String!) { updateDocument(id: $id, data: {title: \"Newer\"}, publish: false) { revision } }")
                .variables(Variables::from_json(serde_json::json!({ "id": id }))),
        )
        .await;
    assert!(saved.errors.is_empty(), "{:?}", saved.errors);
    let stale = schema
        .execute(
            Request::new("mutation ($id: String!, $rev: Int) { publishDocument(id: $id, expectedRevision: $rev) }")
                .variables(Variables::from_json(
                    serde_json::json!({ "id": id, "rev": read_revision }),
                )),
        )
        .await;
    assert!(!stale.errors.is_empty(), "stale publish must be refused");
}

#[tokio::test]
async fn graphql_refuses_alias_amplification_beyond_the_complexity_limit() {
    let schema = graphql::limited_schema_builder()
        .data(Arc::new(
            Registry::from_yaml("collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text}\n").unwrap(),
        ))
        .finish();
    let query = format!(
        "{{ {} }}",
        (0..graphql::MAX_QUERY_COMPLEXITY + 500)
            .map(|n| format!("a{n}: listDocuments(type: \"articles\") {{ id }}"))
            .collect::<Vec<_>>()
            .join(" ")
    );
    let response = schema.execute(query).await;
    assert!(
        response
            .errors
            .iter()
            .any(|e| e.message.to_lowercase().contains("complex")),
        "{:?}",
        response.errors
    );
}

#[tokio::test]
async fn unpublish_document_removes_the_published_snapshot() {
    let schema = create_test_schema().await;
    let created = schema
        .execute(
            r#"mutation { createDocument(type: "articles", publish: true, data: {title: "Gone soon"}) { id } }"#,
        )
        .await
        .into_result()
        .unwrap()
        .data
        .into_json()
        .unwrap();
    let id = created["createDocument"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let response = schema
        .execute(
            Request::new("mutation ($id: String!) { unpublishDocument(id: $id) }")
                .variables(Variables::from_json(serde_json::json!({ "id": id }))),
        )
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    assert_eq!(
        response.data.into_json().unwrap()["unpublishDocument"],
        serde_json::json!(true)
    );
}

/// Translation and schedule mutations apply the type policy and ownership rules, the same
/// as record mutations. A custom role limited to its own records must not change another
/// author's translations or schedule.
#[tokio::test]
async fn translation_and_schedule_mutations_enforce_own_only_policy() {
    use storage::{AccessScope, Role, RoleDefinition, RolePermission};
    let yaml = r#"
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
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repository: Arc<dyn Repository> =
        Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    repository
        .upsert_role(RoleDefinition {
            slug: "contributor".into(),
            name: "Contributor".into(),
            description: String::new(),
            is_system: false,
            is_admin: false,
            created_at: "1".into(),
            updated_at: "1".into(),
        })
        .await
        .unwrap();
    repository
        .upsert_role_permission(RolePermission {
            role_slug: "contributor".into(),
            record_type: "articles".into(),
            create_scope: AccessScope::Own,
            read_scope: AccessScope::All,
            update_scope: AccessScope::Own,
            delete_scope: AccessScope::Own,
            publish_scope: AccessScope::Own,
            approve_scope: AccessScope::None,
            request_review_scope: AccessScope::None,
            field_rules: Default::default(),
        })
        .await
        .unwrap();
    let service = Arc::new(ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repository),
    ));
    let record = service
        .create_draft_by(
            "articles",
            serde_json::json!({"title": "Owned"}),
            Some("u-owner".into()),
        )
        .await
        .unwrap();
    assert!(service.publish(&record.id).await.unwrap());
    service
        .save_translation(&record.id, "pl", serde_json::json!({"title": "Własny"}))
        .await
        .unwrap();
    service.publish_translation(&record.id, "pl").await.unwrap();

    let schema_for = |user: &str| {
        Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(Arc::clone(&registry))
            .data(Arc::clone(&service))
            .data(application::ApiActor::new(
                user.to_string(),
                String::new(),
                Role::Custom("contributor".into()),
                None,
            ))
            .finish()
    };

    // Another contributor is refused on every translation mutation.
    let other = schema_for("u-other");
    for mutation in [
        format!(
            r#"mutation {{ publishTranslation(id: "{}", locale: "pl") }}"#,
            record.id
        ),
        format!(
            r#"mutation {{ unpublishTranslation(id: "{}", locale: "pl") }}"#,
            record.id
        ),
        format!(
            r#"mutation {{ deleteTranslation(id: "{}", locale: "pl") }}"#,
            record.id
        ),
        format!(
            r#"mutation {{ saveTranslation(id: "{}", locale: "pl", data: {{title: "Obcy"}}) {{ id }} }}"#,
            record.id
        ),
    ] {
        let response = other.execute(Request::new(mutation.clone())).await;
        assert!(!response.errors.is_empty(), "not refused: {mutation}");
    }
    let still = service
        .preview_record_view_localized(&record.id, Some("pl"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        still.record.data["title"], "Własny",
        "translation changed by another author"
    );

    // The owner may still publish.
    let owner = schema_for("u-owner");
    let response = owner
        .execute(Request::new(format!(
            r#"mutation {{ publishTranslation(id: "{}", locale: "pl") }}"#,
            record.id
        )))
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
}

/// A translator may save the localised fields it can write, and a read-only localised field
/// keeps its overlay value: the mutation is refused rather than overwriting or clearing it.
#[tokio::test]
async fn translation_save_keeps_read_only_localised_fields() {
    use storage::{AccessScope, Role, RoleDefinition, RolePermission};
    let yaml = r#"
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
      notes: {type: text, localized: true}
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repository: Arc<dyn Repository> =
        Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    repository
        .upsert_role(RoleDefinition {
            slug: "translator".into(),
            name: "Translator".into(),
            description: String::new(),
            is_system: false,
            is_admin: false,
            created_at: "1".into(),
            updated_at: "1".into(),
        })
        .await
        .unwrap();
    repository
        .upsert_role_permission(RolePermission {
            role_slug: "translator".into(),
            record_type: "articles".into(),
            create_scope: AccessScope::None,
            read_scope: AccessScope::All,
            update_scope: AccessScope::All,
            delete_scope: AccessScope::None,
            publish_scope: AccessScope::None,
            approve_scope: AccessScope::None,
            request_review_scope: AccessScope::None,
            field_rules: std::collections::BTreeMap::from([(
                "notes".to_string(),
                storage::FieldAccess::ReadOnly,
            )]),
        })
        .await
        .unwrap();
    let service = Arc::new(ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repository),
    ));
    let record = service
        .create_draft(
            "articles",
            serde_json::json!({"title": "Hello", "notes": "Base"}),
        )
        .await
        .unwrap();
    service
        .save_translation(
            &record.id,
            "pl",
            serde_json::json!({"title": "Cześć", "notes": "Stara notatka"}),
        )
        .await
        .unwrap();
    let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .data(application::ApiActor::new(
            "u-translator".to_string(),
            String::new(),
            Role::Custom("translator".into()),
            None,
        ))
        .finish();

    let refused = schema
        .execute(Request::new(format!(
            r#"mutation {{ saveTranslation(id: "{}", locale: "pl", data: {{notes: "Nowa"}}) {{ id }} }}"#,
            record.id
        )))
        .await;
    assert!(!refused.errors.is_empty(), "read-only field was written");
    let title = schema
        .execute(Request::new(format!(
            r#"mutation {{ saveTranslation(id: "{}", locale: "pl", data: {{title: "Witaj"}}) {{ id }} }}"#,
            record.id
        )))
        .await;
    assert!(title.errors.is_empty(), "{:?}", title.errors);

    let stored = repository
        .get_translation(&record.id, "pl")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.data["notes"], "Stara notatka");
    assert_eq!(stored.data["title"], "Witaj");
}

/// The public GraphQL queries never return a hidden value, in any locale or view.
#[tokio::test]
async fn public_graphql_queries_leave_out_hidden_values() {
    const SECRET: &str = "graphql-matrix-secret";
    let yaml = r#"
locales:
  default: en
  supported: [en, pl]
singletons:
  site:
    name: Site
    singular_name: Site
    permissions:
      hidden_from_public: [margin_note]
    fields:
      site_name: {type: text}
      margin_note: {type: text}
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: default
    permissions:
      hidden_from_public: [internal_notes]
    fields:
      title: {type: text, localized: true}
      slug: {type: slug, uses: title, localized: true}
      internal_notes: {type: text, localized: true}
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repository: Arc<dyn Repository> =
        Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repository),
    ));
    let site = service
        .create_draft(
            "site",
            serde_json::json!({"site_name": "Seder", "margin_note": SECRET}),
        )
        .await
        .unwrap();
    service.publish(&site.id).await.unwrap();
    let article = service
        .create_draft(
            "articles",
            serde_json::json!({"title": "Hello", "slug": "hello", "internal_notes": SECRET}),
        )
        .await
        .unwrap();
    service.publish(&article.id).await.unwrap();
    service
        .save_translation(
            &article.id,
            "pl",
            serde_json::json!({"title": "Cześć", "slug": "czesc", "internal_notes": SECRET}),
        )
        .await
        .unwrap();
    service
        .publish_translation(&article.id, "pl")
        .await
        .unwrap();

    let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(registry)
        .data(service)
        .finish();
    let queries = [
        r#"{ getSingleton(type: "site") { data } }"#.to_string(),
        format!(r#"{{ getDocument(id: "{}") {{ data }} }}"#, article.id),
        format!(
            r#"{{ getDocument(id: "{}", locale: "pl") {{ data }} }}"#,
            article.id
        ),
        r#"{ getDocumentBySlug(type: "articles", slug: "hello") { data } }"#.to_string(),
        r#"{ getDocumentBySlug(type: "articles", slug: "czesc", locale: "pl") { data } }"#
            .to_string(),
        r#"{ listDocuments(type: "articles") { data } }"#.to_string(),
        format!(
            r#"{{ getLocalizedDocument(baseId: "{}", locale: "pl") {{ data }} }}"#,
            article.id
        ),
    ];
    for query in queries {
        let response = schema.execute(Request::new(query.clone())).await;
        assert!(response.errors.is_empty(), "{query}: {:?}", response.errors);
        let text = response.data.to_string();
        assert!(!text.contains(SECRET), "{query} leaked: {text}");
    }
}

/// The author of a review request cannot decide it, even through GraphQL.
#[tokio::test]
async fn review_author_cannot_approve_their_own_request_through_graphql() {
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    workflow: approval
    fields:
      title: {type: text}
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repository: Arc<dyn Repository> =
        Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repository),
    ));
    let draft = service
        .create_draft_by(
            "articles",
            serde_json::json!({"title": "Mine"}),
            Some("u-author".into()),
        )
        .await
        .unwrap();
    service.request_review(&draft.id, "u-author").await.unwrap();

    let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(registry)
        .data(Arc::clone(&service))
        .data(application::ApiActor::new(
            "u-author".to_string(),
            String::new(),
            storage::Role::Admin,
            None,
        ))
        .finish();
    let response = schema
        .execute(Request::new(format!(
            r#"mutation {{ decideReview(id: "{}", decision: APPROVE) }}"#,
            draft.id
        )))
        .await;
    assert!(!response.errors.is_empty(), "author approved own request");
    let review = service.current_review(&draft).await.unwrap();
    assert!(
        review.is_none_or(|r| r.status != storage::ReviewStatus::Approved),
        "review was approved"
    );
}

/// GraphQL root fields refused to a role without grants on the record (the matrix below).
const POLICY_GATED_ROOTS: &[&str] = &[
    "getDocument",
    "getDocumentBySlug",
    "listDocuments",
    "getLocalizedDocument",
    "publicationSchedule",
    "createDocument",
    "updateDocument",
    "publishDocument",
    "unpublishDocument",
    "deleteDocument",
    "requestReview",
    "decideReview",
    "setPublicationSchedule",
    "saveTranslation",
    "publishTranslation",
    "unpublishTranslation",
    "deleteTranslation",
];
/// GraphQL root fields that answer anyone by design: they return published content only
/// (`searchDocuments`, `getSingleton`) or do not read stored content (`validateDocument`,
/// `tableGrid`). A new root field must be listed in one of the two lists.
const PUBLIC_ROOTS: &[&str] = &[
    "searchDocuments",
    "searchDocumentsPage",
    "listDocumentsPage",
    "getSingleton",
    "validateDocument",
    "tableGrid",
];

/// Every root field in the served schema is classified above, and no classified name is
/// missing from the schema. A new operation fails here until someone decides its policy.
#[tokio::test]
async fn every_graphql_root_field_is_classified_for_policy() {
    let registry = Arc::new(Registry::from_yaml("collections: {}").unwrap());
    let repository: Arc<dyn Repository> =
        Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(ContentService::new(Arc::clone(&registry), repository));
    let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(registry)
        .data(service)
        .finish();
    let response = schema
        .execute(Request::new(
            "{ __schema { queryType { fields { name } } mutationType { fields { name } } } }",
        ))
        .await;
    assert!(response.errors.is_empty(), "{:?}", response.errors);
    let json = response.data.into_json().unwrap();
    let mut served: Vec<String> = Vec::new();
    for root in ["queryType", "mutationType"] {
        for field in json["__schema"][root]["fields"].as_array().unwrap() {
            served.push(field["name"].as_str().unwrap().to_string());
        }
    }
    let classified: Vec<&str> = POLICY_GATED_ROOTS
        .iter()
        .chain(PUBLIC_ROOTS.iter())
        .copied()
        .collect();
    let unclassified: Vec<&String> = served
        .iter()
        .filter(|name| !classified.contains(&name.as_str()))
        .collect();
    assert!(
        unclassified.is_empty(),
        "root fields without a policy decision: {unclassified:?}"
    );
    let missing: Vec<&&str> = classified
        .iter()
        .filter(|name| !served.iter().any(|served| served == **name))
        .collect();
    assert!(
        missing.is_empty(),
        "classified roots not in the schema: {missing:?}"
    );
}

/// A custom role with no grants must not change, publish or read a draft through GraphQL,
/// and its responses must never carry the draft's title.
#[tokio::test]
async fn deny_all_role_is_refused_on_every_graphql_document_operation() {
    use storage::Role;
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repository: Arc<dyn Repository> =
        Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repository),
    ));
    let record = service
        .create_draft("articles", serde_json::json!({"title": "Secret Title"}))
        .await
        .unwrap();
    let schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .data(application::ApiActor::new(
            "u-outsider".to_string(),
            String::new(),
            Role::Custom("outsider".into()),
            None,
        ))
        .finish();

    let id = &record.id;
    let queries = [
        format!(r#"{{ getDocument(id: "{id}") {{ id title: data }} }}"#),
        r#"{ getDocumentBySlug(type: "articles", slug: "secret-title") { id } }"#.to_string(),
        r#"{ listDocuments(type: "articles") { id } }"#.to_string(),
        format!(r#"{{ getLocalizedDocument(id: "{id}", locale: "pl") {{ id }} }}"#),
        format!(r#"{{ publicationSchedule(id: "{id}") {{ __typename }} }}"#),
        r#"{ searchDocuments(query: "Secret") { id } }"#.to_string(),
    ];
    let mutations = [
        r#"mutation { createDocument(type: "articles", data: {title: "Injected"}) { id } }"#
            .to_string(),
        format!(
            r#"mutation {{ updateDocument(id: "{id}", data: {{title: "Injected"}}) {{ id }} }}"#
        ),
        format!(r#"mutation {{ publishDocument(id: "{id}") }}"#),
        format!(r#"mutation {{ unpublishDocument(id: "{id}") }}"#),
        format!(r#"mutation {{ deleteDocument(id: "{id}") }}"#),
        format!(r#"mutation {{ requestReview(id: "{id}") }}"#),
        format!(r#"mutation {{ decideReview(id: "{id}", decision: APPROVE) }}"#),
        format!(
            r#"mutation {{ saveTranslation(id: "{id}", locale: "pl", data: {{title: "Injected"}}) {{ id }} }}"#
        ),
        format!(r#"mutation {{ publishTranslation(id: "{id}", locale: "pl") }}"#),
        format!(r#"mutation {{ deleteTranslation(id: "{id}", locale: "pl") }}"#),
        format!(r#"mutation {{ unpublishTranslation(id: "{id}", locale: "pl") }}"#),
        format!(
            r#"mutation {{ setPublicationSchedule(id: "{id}", input: {{revision: "1", version: "1"}}) {{ __typename }} }}"#
        ),
    ];

    let mut failures = Vec::new();
    for query in queries.iter() {
        let response = schema.execute(Request::new(query.clone())).await;
        let data = response.data.to_string();
        if data.contains("Secret Title") {
            failures.push(format!("query leaked the title: {query}"));
        }
        // Policy-gated reads are refused outright, not answered with an empty result.
        if query.contains("publicationSchedule(") && response.errors.is_empty() {
            failures.push(format!("schedule read was accepted: {query}"));
        }
    }
    for mutation in mutations.iter() {
        let response = schema.execute(Request::new(mutation.clone())).await;
        if response.errors.is_empty() {
            failures.push(format!("mutation was accepted: {mutation}"));
        }
    }

    // Every root field the policy governs is exercised above, so a new policy-gated operation
    // is added to both lists or fails the enumeration test below.
    let exercised: Vec<&String> = queries.iter().chain(mutations.iter()).collect();
    for root in POLICY_GATED_ROOTS {
        assert!(
            exercised.iter().any(|op| op.contains(&format!("{root}("))),
            "policy-gated operation {root} is not exercised by the deny-all matrix"
        );
    }
    let stored = service.preview(id).await.unwrap().unwrap();
    assert_eq!(stored.data["title"], "Secret Title", "the draft changed");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// An own-only role sees and changes only its own drafts through GraphQL: another user of the
/// same role is refused on every document operation for them, and no response carries the title.
#[tokio::test]
async fn own_only_role_is_refused_on_other_users_documents_through_graphql() {
    use storage::{AccessScope, Role, RoleDefinition, RolePermission};
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: {type: text, required: true}
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repository: Arc<dyn Repository> =
        Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    repository
        .upsert_role(RoleDefinition {
            slug: "copywriter".into(),
            name: "Copywriter".into(),
            description: String::new(),
            is_system: false,
            is_admin: false,
            created_at: "1".into(),
            updated_at: "1".into(),
        })
        .await
        .unwrap();
    repository
        .upsert_role_permission(RolePermission {
            role_slug: "copywriter".into(),
            record_type: "articles".into(),
            create_scope: AccessScope::Own,
            read_scope: AccessScope::Own,
            update_scope: AccessScope::Own,
            delete_scope: AccessScope::Own,
            publish_scope: AccessScope::Own,
            approve_scope: AccessScope::None,
            request_review_scope: AccessScope::None,
            field_rules: Default::default(),
        })
        .await
        .unwrap();
    let service = Arc::new(ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repository),
    ));
    let record = service
        .create_draft_by(
            "articles",
            serde_json::json!({"title": "Secret Title"}),
            Some("u-alice".into()),
        )
        .await
        .unwrap();
    let schema_for = |user: &str| {
        Schema::build(QueryRoot, MutationRoot, EmptySubscription)
            .data(Arc::clone(&registry))
            .data(Arc::clone(&service))
            .data(application::ApiActor::new(
                user.to_string(),
                String::new(),
                Role::Custom("copywriter".into()),
                None,
            ))
            .finish()
    };

    // Alice, the owner, can read her draft: the role is not deny-all in disguise.
    let alice = schema_for("u-alice");
    let response = alice
        .execute(Request::new(format!(
            r#"{{ getDocument(id: "{}") {{ id }} }}"#,
            record.id
        )))
        .await;
    assert!(
        response.errors.is_empty(),
        "owner refused: {:?}",
        response.errors
    );

    let bob = schema_for("u-bob");
    let id = &record.id;
    let queries = [
        format!(r#"{{ getDocument(id: "{id}") {{ id title: data }} }}"#),
        format!(r#"{{ getLocalizedDocument(id: "{id}", locale: "pl") {{ id }} }}"#),
        format!(r#"{{ publicationSchedule(id: "{id}") {{ __typename }} }}"#),
    ];
    let mutations = [
        format!(
            r#"mutation {{ updateDocument(id: "{id}", data: {{title: "Injected"}}) {{ id }} }}"#
        ),
        format!(r#"mutation {{ publishDocument(id: "{id}") }}"#),
        format!(r#"mutation {{ unpublishDocument(id: "{id}") }}"#),
        format!(r#"mutation {{ deleteDocument(id: "{id}") }}"#),
        format!(r#"mutation {{ requestReview(id: "{id}") }}"#),
        format!(r#"mutation {{ decideReview(id: "{id}", decision: APPROVE) }}"#),
        format!(
            r#"mutation {{ setPublicationSchedule(id: "{id}", input: {{revision: "1", version: "1"}}) {{ __typename }} }}"#
        ),
        format!(
            r#"mutation {{ saveTranslation(id: "{id}", locale: "pl", data: {{title: "Injected"}}) {{ id }} }}"#
        ),
        format!(r#"mutation {{ publishTranslation(id: "{id}", locale: "pl") }}"#),
        format!(r#"mutation {{ unpublishTranslation(id: "{id}", locale: "pl") }}"#),
        format!(r#"mutation {{ deleteTranslation(id: "{id}", locale: "pl") }}"#),
    ];
    let mut failures = Vec::new();
    for query in queries.iter() {
        let response = bob.execute(Request::new(query.clone())).await;
        if response.data.to_string().contains("Secret Title") {
            failures.push(format!("query leaked the title: {query}"));
        }
    }
    for mutation in mutations.iter() {
        let response = bob.execute(Request::new(mutation.clone())).await;
        if response.errors.is_empty() {
            failures.push(format!(
                "mutation reached another user's document: {mutation}"
            ));
        }
    }
    let stored = service.preview(id).await.unwrap().unwrap();
    assert_eq!(stored.data["title"], "Secret Title", "the draft changed");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[tokio::test]
async fn document_status_is_shown_only_to_callers_who_can_read_the_draft() {
    let registry = Arc::new(
        Registry::from_yaml(
            "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text, required: true}\n",
        )
        .unwrap(),
    );
    let repository: Arc<dyn Repository> =
        Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repository),
    ));
    let authorised = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(Arc::clone(&registry))
        .data(Arc::clone(&service))
        .data(MutationAccess(true))
        .finish();
    let anonymous = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(registry)
        .data(Arc::clone(&service))
        .finish();
    let execute = |schema: Schema<QueryRoot, MutationRoot, EmptySubscription>, query: String| async move {
        let response = schema.execute(query).await;
        assert!(response.errors.is_empty(), "{:?}", response.errors);
        response.data.into_json().unwrap()
    };

    // A draft: the authorised mutation response shows it, the public read has no status.
    let draft = execute(
        authorised.clone(),
        r#"mutation { createDocument(type: "articles", publish: false, data: {title: "One"}) { id status } }"#
            .to_string(),
    )
    .await;
    let draft_id = draft["createDocument"]["id"].as_str().unwrap().to_string();
    assert_eq!(
        draft["createDocument"]["status"],
        serde_json::json!("draft")
    );
    let public_draft = execute(
        anonymous.clone(),
        format!(r#"{{ getDocument(id: "{draft_id}") {{ status }} }}"#),
    )
    .await;
    assert!(public_draft["getDocument"].is_null());

    // Published with newer draft changes: the authorised update reports `changed`.
    let published = execute(
        authorised.clone(),
        r#"mutation { createDocument(type: "articles", publish: true, data: {title: "Two"}) { id status } }"#
            .to_string(),
    )
    .await;
    let id = published["createDocument"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        published["createDocument"]["status"],
        serde_json::json!("published")
    );
    let changed = execute(
        authorised.clone(),
        format!(
            r#"mutation {{ updateDocument(id: "{id}", data: {{title: "Three"}}) {{ status }} }}"#
        ),
    )
    .await;
    assert_eq!(
        changed["updateDocument"]["status"],
        serde_json::json!("changed")
    );

    // Anonymous readers of the published record still never get the status.
    let public = execute(
        anonymous,
        format!(r#"{{ getDocument(id: "{id}") {{ status }} }}"#),
    )
    .await;
    assert!(public["getDocument"]["status"].is_null());
}

#[tokio::test]
async fn list_and_search_cost_follows_their_limit() {
    let schema = graphql::limited_schema_builder()
        .data(Arc::new(
            Registry::from_yaml(
                "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title: {type: text, required: true}\n",
            )
            .unwrap(),
        ))
        .finish();
    let complex = |errors: &[async_graphql::ServerError]| {
        errors
            .iter()
            .any(|e| e.message.to_lowercase().contains("complex"))
    };

    // Sixty aliases of a 100-row page are 6000 rows of work: refused before any resolver runs.
    let wide = format!(
        "{{ {} }}",
        (0..60)
            .map(|n| format!(
                "a{n}: listDocuments(type: \"articles\", options: {{limit: 100}}) {{ id }}"
            ))
            .collect::<Vec<_>>()
            .join(" ")
    );
    let response = schema.execute(wide).await;
    assert!(complex(&response.errors), "{:?}", response.errors);

    // One 100-row page is within budget, including all scalar/publication/asset fields.
    let one = schema
        .execute(r#"{ listDocuments(type: "articles", options: {limit: 100}) { id recordType data revision createdAt updatedAt locale baseId requestedLocale resolvedLocale fieldLocales constants status firstPublishedAt lastPublishedAt assets alternates { locale slug isDefault } } }"#)
        .await;
    assert!(!complex(&one.errors), "{:?}", one.errors);
    let nested = schema
        .execute(r#"{ listDocuments(type: "articles", options: {limit: 50}) { id assets } }"#)
        .await;
    assert!(!complex(&nested.errors), "{:?}", nested.errors);
    let search = schema
        .execute(r#"{ searchDocuments(query: "x", limit: 50) { id } }"#)
        .await;
    assert!(!complex(&search.errors), "{:?}", search.errors);
}

/// Contract test (ADR 0094, `seder-gri.20`): GraphQL errors carry stable `extensions.code`
/// values matching REST error categories.
#[tokio::test]
async fn graphql_errors_carry_stable_extension_codes() {
    let schema = create_test_schema().await;

    let bad_limit = schema
        .execute(r#"{ listDocuments(type: "articles", options: { limit: 0 }) { id } }"#)
        .await;
    assert_eq!(
        bad_limit.errors[0]
            .extensions
            .as_ref()
            .and_then(|e| e.get("code"))
            .and_then(|v| v.clone().into_json().ok()),
        Some(serde_json::json!("BAD_USER_INPUT"))
    );

    let unauth = schema
        .execute(
            Request::new(r#"mutation { deleteDocument(id: "missing") }"#)
                .data(MutationAccess(false)),
        )
        .await;
    assert_eq!(
        unauth.errors[0]
            .extensions
            .as_ref()
            .and_then(|e| e.get("code"))
            .and_then(|v| v.clone().into_json().ok()),
        Some(serde_json::json!("UNAUTHENTICATED"))
    );

    let created = schema
        .execute(
            Request::new(r#"mutation { createDocument(type: "articles", data: { title: "Conflict" }) { id } }"#)
                .data(MutationAccess(true)),
        )
        .await
        .into_result()
        .unwrap()
        .data
        .into_json()
        .unwrap();
    let created_id = created["createDocument"]["id"].as_str().unwrap();
    let stale_pub = schema
        .execute(
            Request::new(format!(
                r#"mutation {{ publishDocument(id: "{created_id}", expectedRevision: 99) }}"#
            ))
            .data(MutationAccess(true)),
        )
        .await;
    assert_eq!(
        stale_pub.errors[0]
            .extensions
            .as_ref()
            .and_then(|e| e.get("code"))
            .and_then(|v| v.clone().into_json().ok()),
        Some(serde_json::json!("CONFLICT"))
    );

    let not_found = schema
        .execute(
            Request::new(
                r#"mutation { updateDocument(id: "no-such-id", data: { title: "X" }) { id } }"#,
            )
            .data(MutationAccess(true)),
        )
        .await;
    assert_eq!(
        not_found.errors[0]
            .extensions
            .as_ref()
            .and_then(|e| e.get("code"))
            .and_then(|v| v.clone().into_json().ok()),
        Some(serde_json::json!("NOT_FOUND"))
    );
}

/// Contract test (ADR 0094, `seder-gri.19` and `seder-gri.7`): `listDocumentsPage` and
/// `searchDocumentsPage` return `{ items, hasNext }`, and selecting `assets`,
/// `firstPublishedAt`, and `lastPublishedAt` resolves cleanly via batched preloading.
#[tokio::test]
async fn graphql_pages_report_has_next_and_resolve_batched_assets_and_timestamps() {
    let schema = create_test_schema().await;
    for i in 1..=3 {
        let mutation = format!(
            r#"mutation {{ createDocument(type: "articles", publish: true, data: {{ title: "Page Item {i}" }}) {{ id }} }}"#
        );
        schema
            .execute(Request::new(mutation).data(MutationAccess(true)))
            .await
            .into_result()
            .unwrap();
    }

    let page1 = schema
        .execute(
            r#"{
                listDocumentsPage(type: "articles", options: { limit: 2, offset: 0 }) {
                    hasNext
                    items { id assets firstPublishedAt lastPublishedAt }
                }
            }"#,
        )
        .await
        .into_result()
        .unwrap()
        .data
        .into_json()
        .unwrap();
    assert_eq!(page1["listDocumentsPage"]["hasNext"], true);
    let counted = schema
        .execute(
            r#"{
                listDocumentsPage(type: "articles", options: { limit: 2, offset: 2 }) { total }
            }"#,
        )
        .await
        .into_result()
        .unwrap()
        .data
        .into_json()
        .unwrap();
    assert_eq!(counted["listDocumentsPage"]["total"], 3);
    let items = page1["listDocumentsPage"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert!(items[0]["firstPublishedAt"].is_string());
    assert!(items[0]["lastPublishedAt"].is_string());

    let page2 = schema
        .execute(
            r#"{
                listDocumentsPage(type: "articles", options: { limit: 2, offset: 2 }) {
                    hasNext
                    items { id }
                }
            }"#,
        )
        .await
        .into_result()
        .unwrap()
        .data
        .into_json()
        .unwrap();
    assert_eq!(page2["listDocumentsPage"]["hasNext"], false);
    assert_eq!(
        page2["listDocumentsPage"]["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let search_page = schema
        .execute(
            r#"{
                searchDocumentsPage(query: "Page Item", limit: 2, offset: 0) {
                    hasNext
                    items { id title }
                }
            }"#,
        )
        .await
        .into_result()
        .unwrap()
        .data
        .into_json()
        .unwrap();
    assert_eq!(search_page["searchDocumentsPage"]["hasNext"], true);
    assert_eq!(
        search_page["searchDocumentsPage"]["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn graphql_mutations_persist_transactional_audit_events() {
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title: { type: text, required: true }
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());
    let repo: Arc<dyn storage::Repository> =
        Arc::new(SqliteRepository::connect(":memory:").await.unwrap());
    let service = Arc::new(ContentService::new(
        Arc::clone(&registry),
        Arc::clone(&repo),
    ));
    let schema = graphql::limited_schema_builder()
        .data(service)
        .data(registry)
        .finish();
    let actor = || {
        application::ApiActor::new(
            "gql-user-1".into(),
            "gql-admin".into(),
            application::Role::Admin,
            None,
        )
    };

    let created = schema
        .execute(
            Request::new(
                r#"mutation { createDocument(type: "articles", data: { title: "Audited GQL" }) { id revision } }"#,
            )
            .data(actor()),
        )
        .await
        .into_result()
        .unwrap()
        .data
        .into_json()
        .unwrap();
    let id = created["createDocument"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    schema
        .execute(
            Request::new(format!(
                r#"mutation {{ updateDocument(id: "{id}", data: {{ title: "Audited GQL v2" }}) {{ id revision }} }}"#
            ))
            .data(actor()),
        )
        .await
        .into_result()
        .unwrap();

    schema
        .execute(
            Request::new(format!(r#"mutation {{ publishDocument(id: "{id}") }}"#)).data(actor()),
        )
        .await
        .into_result()
        .unwrap();

    schema
        .execute(
            Request::new(format!(r#"mutation {{ unpublishDocument(id: "{id}") }}"#)).data(actor()),
        )
        .await
        .into_result()
        .unwrap();

    schema
        .execute(
            Request::new(format!(r#"mutation {{ deleteDocument(id: "{id}") }}"#)).data(actor()),
        )
        .await
        .into_result()
        .unwrap();

    let events = repo.list_audit_events(50, 0).await.unwrap();
    let actions: Vec<&str> = events
        .iter()
        .filter(|e| e.resource_id == id)
        .map(|e| e.action.as_str())
        .collect();
    for expected in ["create", "update", "publish", "unpublish", "delete"] {
        assert!(
            actions.contains(&expected),
            "GraphQL mutation '{expected}' must persist an audit event, got {actions:?}"
        );
    }
    assert!(events
        .iter()
        .filter(|e| e.resource_id == id)
        .all(|e| e.actor_username == "gql-admin" && e.actor_id.as_deref() == Some("gql-user-1")));
}
