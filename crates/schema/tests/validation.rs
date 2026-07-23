use schema::{validate::validate, Registry};
use serde_json::json;

#[test]
fn test_valid_document_passes() {
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
"#;
    let registry = Registry::from_yaml(yaml).unwrap();
    let data = json!({"title": "Hello"});
    assert!(validate("articles", &data, &registry).is_ok());
}

#[test]
fn test_missing_required_field_fails() {
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
"#;
    let registry = Registry::from_yaml(yaml).unwrap();
    let data = json!({});

    let result = validate("articles", &data, &registry);
    assert!(result.is_err());

    let errors = result.unwrap_err();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].path, "title");
    assert_eq!(errors[0].message, "required field missing");
}

#[test]
fn test_max_length_violation_fails() {
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        max_length: 5
"#;
    let registry = Registry::from_yaml(yaml).unwrap();
    let data = json!({"title": "too long"});

    let result = validate("articles", &data, &registry);
    assert!(result.is_err());

    let errors = result.unwrap_err();
    assert_eq!(errors[0].path, "title");
    assert!(errors[0].message.contains("max_length"));
}

#[test]
fn test_unknown_field_fails() {
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
"#;
    let registry = Registry::from_yaml(yaml).unwrap();
    let data = json!({"title": "OK", "unknown": "bad"});

    let result = validate("articles", &data, &registry);
    assert!(result.is_err());

    let errors = result.unwrap_err();
    assert_eq!(errors[0].path, "unknown");
    assert_eq!(errors[0].message, "unknown field");
}

#[test]
fn test_integer_min_max_validation() {
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      views:
        type: integer
        min: 0
        max: 100
"#;
    let registry = Registry::from_yaml(yaml).unwrap();

    // Valid
    assert!(validate("articles", &json!({"views": 50}), &registry).is_ok());

    // Below min
    let result = validate("articles", &json!({"views": -1}), &registry);
    assert!(result.is_err());
    assert!(result.unwrap_err()[0].message.contains("min"));

    // Above max
    let result = validate("articles", &json!({"views": 101}), &registry);
    assert!(result.is_err());
    assert!(result.unwrap_err()[0].message.contains("max"));
}
