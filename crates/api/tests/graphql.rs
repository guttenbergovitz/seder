use async_graphql::{EmptyMutation, EmptySubscription, Request, Schema};
use schema::Registry;
use std::sync::Arc;

mod graphql {
    include!("../src/graphql.rs");
}
use graphql::QueryRoot;

fn create_test_schema() -> Schema<QueryRoot, EmptyMutation, EmptySubscription> {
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

    Schema::build(QueryRoot, EmptyMutation, EmptySubscription)
        .data(registry)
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
