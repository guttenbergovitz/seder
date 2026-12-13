use schema::{
    validate::{validate, validate_registry},
    Registry,
};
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

#[test]
fn collection_validates_ordered_items_and_nested_fields() {
    let registry = Registry::from_yaml(
        "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      sections:\n        type: collection\n        limit: 3\n        fields:\n          heading:\n            type: text\n            required: true\n          featured:\n            type: boolean\n",
    )
    .unwrap();
    let data = json!({
        "sections": [
            {"heading": "First", "featured": true},
            {"heading": "Second", "featured": false}
        ]
    });

    assert!(validate("pages", &data, &registry).is_ok());
}

#[test]
fn collection_reports_indexed_nested_errors_and_limit_violations() {
    let registry = Registry::from_yaml(
        "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      sections:\n        type: collection\n        limit: 1\n        fields:\n          heading:\n            type: text\n            required: true\n",
    )
    .unwrap();
    let errors = validate(
        "pages",
        &json!({"sections": [{"unexpected": true}, {"heading": 2}]}),
        &registry,
    )
    .unwrap_err();
    let paths = errors
        .iter()
        .map(|error| error.path.as_str())
        .collect::<Vec<_>>();

    assert!(paths.contains(&"sections"));
    assert!(paths.contains(&"sections[0].unexpected"));
    assert!(paths.contains(&"sections[0].heading"));
    assert!(paths.contains(&"sections[1].heading"));
}

#[test]
fn registry_rejects_invalid_collection_limits_and_nested_collections() {
    let zero_limit = Registry::from_yaml(
        "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      sections:\n        type: collection\n        limit: 0\n        fields:\n          heading:\n            type: text\n",
    )
    .unwrap();
    let errors = validate_registry(&zero_limit).unwrap_err();
    assert!(errors[0].message.contains("limit must be"));

    let nested = Registry::from_yaml(
        "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      sections:\n        type: collection\n        fields:\n          nested:\n            type: collection\n            fields:\n              heading:\n                type: text\n",
    )
    .unwrap();
    let errors = validate_registry(&nested).unwrap_err();
    assert!(errors[0]
        .message
        .contains("cannot contain another collection"));
}

#[test]
fn textarea_counts_unicode_characters_and_select_checks_configured_values() {
    let registry = Registry::from_yaml(
        "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      summary:\n        type: textarea\n        required: true\n        max_length: 4\n      status:\n        type: select\n        options:\n          draft: Draft\n          published: Published\n        default: draft\n",
    )
    .unwrap();
    assert!(validate_registry(&registry).is_ok());
    assert!(validate(
        "articles",
        &json!({"summary": "żółć", "status": "draft"}),
        &registry,
    )
    .is_ok());

    let errors = validate(
        "articles",
        &json!({"summary": "żółć!", "status": "unknown"}),
        &registry,
    )
    .unwrap_err();
    assert!(errors.iter().any(|error| error.path == "summary"));
    assert!(errors.iter().any(|error| error.path == "status"));
}

#[test]
fn registry_rejects_select_without_options_or_with_unknown_default() {
    let empty = Registry::from_yaml(
        "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      status:\n        type: select\n        options: {}\n",
    )
    .unwrap();
    assert!(validate_registry(&empty)
        .unwrap_err()
        .iter()
        .any(|error| error.message.contains("at least one option")));

    let invalid_default = Registry::from_yaml(
        "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      status:\n        type: select\n        options:\n          draft: Draft\n        default: published\n",
    )
    .unwrap();
    assert!(validate_registry(&invalid_default)
        .unwrap_err()
        .iter()
        .any(|error| error.message.contains("default must match")));
}

#[test]
fn publishing_scalar_slugify_handles_unicode_and_separators() {
    use schema::value::slugify;

    assert_eq!(slugify("Zażółć gęślą jaźń"), "zazolc-gesla-jazn");
    assert_eq!(slugify("Déjà vu"), "deja-vu");
    assert_eq!(slugify("Rock & Roll"), "rock-roll");
    assert_eq!(slugify("  foo_bar / 2026  "), "foo-bar-2026");
    assert_eq!(slugify("Straße & Ærø"), "strasse-aero");
}

#[test]
fn publishing_scalar_values_validate_and_reject_bad_shapes() {
    let registry = Registry::from_yaml(
        "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title:\n        type: text\n      slug:\n        type: slug\n        uses: title\n        max_length: 80\n      publication_date:\n        type: date\n      published_at:\n        type: datetime\n      rating:\n        type: number\n        min: 0\n        max: 5\n",
    )
    .unwrap();
    let valid = json!({
        "title": "Hello",
        "slug": "hello-world",
        "publication_date": "2026-02-28",
        "published_at": "2026-12-13T10:15:30Z",
        "rating": 4.5
    });
    assert!(validate("articles", &valid, &registry).is_ok());

    let invalid = json!({
        "title": "Hello",
        "slug": "Not a slug",
        "publication_date": "2026-02-30",
        "published_at": "2026-12-13 10:15",
        "rating": 5.5
    });
    let errors = validate("articles", &invalid, &registry).unwrap_err();
    assert!(errors.iter().any(|error| error.path == "slug"));
    assert!(errors.iter().any(|error| error.path == "publication_date"));
    assert!(errors.iter().any(|error| error.path == "published_at"));
    assert!(errors.iter().any(|error| error.path == "rating"));

    let nested = Registry::from_yaml(
        "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      sections:\n        type: collection\n        fields:\n          slug:\n            type: slug\n          published_at:\n            type: datetime\n          rating:\n            type: number\n",
    )
    .unwrap();
    assert!(validate(
        "pages",
        &json!({"sections": [{"slug": "valid-slug", "published_at": "not-a-date", "rating": "4.5"}]}),
        &nested,
    )
    .unwrap_err()
    .iter()
    .any(|error| error.path == "sections[0].published_at"));
}

#[test]
fn publishing_scalar_registry_rejects_invalid_sources_defaults_and_bounds() {
    let unknown_source = Registry::from_yaml(
        "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      slug:\n        type: slug\n        uses: missing\n",
    )
    .unwrap();
    assert!(validate_registry(&unknown_source)
        .unwrap_err()
        .iter()
        .any(|error| error.message.contains("unknown slug source")));

    let nested_source = Registry::from_yaml(
        "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title:\n        type: text\n      metadata:\n        type: set\n        fields:\n          slug:\n            type: slug\n            uses: title\n",
    )
    .unwrap();
    assert!(validate_registry(&nested_source)
        .unwrap_err()
        .iter()
        .any(|error| error.message.contains("top-level")));

    let conflicting = Registry::from_yaml(
        "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      title:\n        type: text\n      slug:\n        type: slug\n        uses: title\n        default: manual\n",
    )
    .unwrap();
    assert!(validate_registry(&conflicting)
        .unwrap_err()
        .iter()
        .any(|error| error.message.contains("mutually exclusive")));

    let invalid_defaults = Registry::from_yaml(
        "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      slug:\n        type: slug\n        default: 'Not canonical'\n      date:\n        type: date\n        default: '2026-02-30'\n      datetime:\n        type: datetime\n        default: yesterday\n      number:\n        type: number\n        min: 10\n        max: 1\n",
    )
    .unwrap();
    let errors = validate_registry(&invalid_defaults).unwrap_err();
    assert!(errors.iter().any(|error| error.path == "articles.slug"));
    assert!(errors.iter().any(|error| error.path == "articles.date"));
    assert!(errors.iter().any(|error| error.path == "articles.datetime"));
    assert!(errors.iter().any(|error| error.path == "articles.number"));
}
