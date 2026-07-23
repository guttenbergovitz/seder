use async_graphql::{EmptySubscription, Request, Schema};
use schema::Registry;
use std::sync::Arc;
use storage::{Repository, sqlite::SqliteRepository};
use rusqlite::Connection;

mod graphql {
    include!("../src/graphql.rs");
}
use graphql::{MutationRoot, QueryRoot};

fn create_test_schema() -> Schema<QueryRoot, MutationRoot, EmptySubscription> {
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
        max_length: 100
      published:
        type: boolean
        default: false
      views:
        type: integer
        min: 0
"#;
    let registry = Arc::new(Registry::from_yaml(yaml).unwrap());

    let conn = Connection::open_in_memory().unwrap();
    let repo = SqliteRepository::new(conn).unwrap();
    let repo: Arc<dyn Repository> = Arc::new(repo);

    Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(registry)
        .data(repo)
        .finish()
}

#[tokio::test]
async fn test_graphql_valid_document() {
    let schema = create_test_schema();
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
    assert_eq!(data["validateDocument"]["errors"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn test_graphql_missing_required() {
    let schema = create_test_schema();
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
    let schema = create_test_schema();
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
    assert!(errors[0]["message"].as_str().unwrap().contains("max_length"));
}

#[tokio::test]
async fn test_graphql_unknown_field() {
    let schema = create_test_schema();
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
    let schema = create_test_schema();
    let query = r#"
        mutation {
            createDocument(type: "articles", data: {title: "Test Article", published: true, views: 42}) {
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
}

#[tokio::test]
async fn test_graphql_crud_flow() {
    let schema = create_test_schema();

    // Create
    let create_query = r#"
        mutation {
            createDocument(type: "articles", data: {title: "CRUD Test", published: false, views: 0}) {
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
        r#"mutation {{ updateDocument(id: "{}", data: {{title: "Updated", published: true, views: 10}}) {{ id data }} }}"#,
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
    let read_query = format!(
        r#"query {{ getDocument(id: "{}") {{ id }} }}"#,
        id
    );
    let response = schema.execute(Request::new(read_query)).await;
    let data = response.data.into_json().unwrap();
    assert!(data["getDocument"].is_null());
}

#[tokio::test]
async fn test_graphql_list_documents() {
    let schema = create_test_schema();

    // Create multiple documents
    for i in 1..=3 {
        let query = format!(
            r#"mutation {{ createDocument(type: "articles", data: {{title: "Article {}", published: true, views: {}}}) {{ id }} }}"#,
            i, i * 10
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
