//! Integration tests for schema registry and record validation.

use schema::{
    validate::{validate, validate_registry},
    Registry,
};
use serde_json::json;

#[test]
fn relation_filters_require_declared_scalar_fields_and_matching_value_types() {
    let registry = Registry::from_yaml(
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
      reviewer: {type: relation, to: authors, filter: {active: "yes", missing: 1}}
"#,
    )
    .unwrap();
    let errors = validate_registry(&registry).unwrap_err();
    let paths: Vec<_> = errors.iter().map(|error| error.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "articles.reviewer.filter.active",
            "articles.reviewer.filter.missing"
        ]
    );
}

#[test]
fn taxonomy_assignment_declarations_validate_targets_and_collisions() {
    let registry = Registry::from_yaml(
        r"
collections:
  articles:
    name: Articles
    singular_name: Article
    taxonomies: [topics, labels, missing, topics]
    fields:
      labels: {type: text}
taxonomies:
  topics:
    name: Editorial topics
    singular_name: Topic
    fields: {}
  labels:
    name: Labels
    singular_name: Label
    fields: {}
",
    )
    .unwrap();
    let errors = validate_registry(&registry).unwrap_err();
    let paths: Vec<_> = errors.iter().map(|error| error.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "collections.articles.taxonomies[1]",
            "collections.articles.taxonomies[2]",
            "collections.articles.taxonomies[3]",
        ]
    );
    let field = &registry.collections["articles"].fields["topics"];
    assert!(matches!(
        field,
        schema::Field::Relation { required: false, to, multiple: true, .. } if to == "topics"
    ));
    let admin = field.admin().unwrap();
    assert_eq!(admin.label.as_deref(), Some("Editorial topics"));
    assert_eq!(admin.tab.as_deref(), Some("Classification"));
}

#[test]
fn component_block_variants_validate_registry_and_entry_shapes() {
    let yaml = r"
collections:
  pages:
    name: Pages
    singular_name: Page
    fields:
      body:
        type: block
        blocks:
          text:
            fields:
              content: {type: text}
          promo:
            component: promos
components:
  promos:
    name: Promotions
    singular_name: Promotion
    fields:
      label: {type: text, required: true}
";
    let registry = Registry::from_yaml(yaml).unwrap();
    assert!(validate_registry(&registry).is_ok());
    assert!(validate("promos", &json!({"label": "Join"}), &registry).is_ok());
    assert!(Registry::from_yaml(&yaml.replace(
        "component: promos",
        "component: promos\n            fields: {}"
    ))
    .is_err());
    for (from, to, path) in [
        (
            "component: promos",
            "component: pages",
            "pages.body.blocks.promo.component",
        ),
        (
            "component: promos",
            "component: missing",
            "pages.body.blocks.promo.component",
        ),
        ("  promos:", "  pages:", "components.pages"),
    ] {
        let changed = Registry::from_yaml(&yaml.replace(from, to)).unwrap();
        let errors = validate_registry(&changed).unwrap_err();
        assert!(errors.iter().any(|error| error.path == path), "{errors:?}");
    }
    let recursive = yaml.replace(
        "label: {type: text, required: true}",
        "body: {type: block, blocks: {promo: {component: promos}}}",
    );
    let errors = validate_registry(&Registry::from_yaml(&recursive).unwrap()).unwrap_err();
    assert_eq!(errors[0].path, "promos.body.blocks.promo");

    assert!(validate(
        "pages",
        &json!({"body": [
            {"type": "text", "data": {"content": "Opening"}},
            {"type": "promo", "ref": "promo-id"}
        ]}),
        &registry
    )
    .is_ok());
    for (entry, path) in [
        (json!({"type": "promo", "ref": ""}), "body[0].ref"),
        (json!({"type": "promo", "ref": 2}), "body[0].ref"),
        (
            json!({"type": "promo", "ref": "promo-id", "data": {}}),
            "body[0].data",
        ),
        (
            json!({"type": "text", "data": {}, "ref": "promo-id"}),
            "body[0].ref",
        ),
    ] {
        let errors = validate("pages", &json!({"body": [entry]}), &registry).unwrap_err();
        assert_eq!(errors[0].path, path);
    }
}

#[test]
fn registry_resolves_relation_targets_across_record_kinds_and_nested_fields() {
    let yaml = r"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      related: {type: relation, to: articles}
      sections:
        type: collection
        fields:
          tags: {type: relation, to: tags, multiple: true}
      body:
        type: block
        blocks:
          text:
            fields:
              link:
                type: set
                fields:
                  settings: {type: relation, to: site_settings}
singletons:
  site_settings:
    name: Site settings
    singular_name: Site settings
    fields: {}
taxonomies:
  tags:
    name: Tags
    singular_name: Tag
    fields: {}
";
    let registry = Registry::from_yaml(yaml).unwrap();
    assert!(validate_registry(&registry).is_ok());
    for (target, path) in [
        ("articles", "articles.related"),
        ("tags", "articles.sections.tags"),
        ("site_settings", "articles.body.blocks.text.link.settings"),
    ] {
        let invalid = yaml.replace(&format!("to: {target}"), "to: unknown");
        let registry = Registry::from_yaml(&invalid).unwrap();
        let errors = validate_registry(&registry).unwrap_err();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].path, path);
        assert_eq!(errors[0].message, "unknown relation target type 'unknown'");
    }
}

#[test]
fn typed_blocks_validate_variant_shape_fields_and_nesting() {
    let yaml = r"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      body:
        type: block
        required: true
        limit: 3
        blocks:
          text:
            fields:
              type: {type: text}
              content: {type: textarea, required: true}
          quote:
            fields:
              attribution: {type: text}
              details:
                type: set
                fields:
                  url: {type: url}
";
    let registry = Registry::from_yaml(yaml).unwrap();
    assert!(validate_registry(&registry).is_ok());
    for (from, to) in [
        ("limit: 3", "limit: 101"),
        ("          text:", "          '':"),
        ("url: {type: url}", "url: {type: collection, fields: {}}"),
        ("url: {type: url}", "url: {type: block, blocks: {}}"),
    ] {
        let invalid = Registry::from_yaml(&yaml.replace(from, to)).unwrap();
        assert!(validate_registry(&invalid).is_err(), "{from:?} -> {to:?}");
    }

    let data = json!({"body": [
        {"type": "text", "data": {"type": "inline", "content": "Opening"}},
        {"type": "quote", "data": {"attribution": "Ada", "details": {"url": "https://example.com"}}},
        {"type": "text", "data": {"content": "Closing"}}
    ]});
    assert!(validate("articles", &data, &registry).is_ok());
    assert!(validate("articles", &json!({"body": []}), &registry).is_ok());
    assert!(validate("articles", &json!({}), &registry).is_err());
    for (entry, path) in [
        (json!("text"), "body[0]"),
        (json!({"data": {}}), "body[0].type"),
        (json!({"type": "unknown", "data": {}}), "body[0].type"),
        (json!({"type": "text", "data": []}), "body[0].data"),
        (json!({"type": "text", "data": {}}), "body[0].data.content"),
        (
            json!({"type": "quote", "data": {"content": "no"}}),
            "body[0].data.content",
        ),
        (
            json!({"type": "quote", "data": {}, "extra": 1}),
            "body[0].extra",
        ),
        (
            json!({"type": "quote", "data": {"details": {"url": "invalid"}}}),
            "body[0].data.details.url",
        ),
    ] {
        let error = validate("articles", &json!({"body": [entry]}), &registry).unwrap_err();
        assert_eq!(error[0].path, path, "{entry}");
    }
    let mut over_limit = data;
    let items = over_limit["body"].as_array_mut().unwrap();
    items.push(json!({"type": "quote", "data": {}}));
    let errors = validate("articles", &over_limit, &registry).unwrap_err();
    assert_eq!(errors[0].path, "body");
    assert!(errors[0].message.contains("limit 3"));
}

#[test]
fn multiple_selects_validate_shapes_keys_and_limits() {
    let yaml = r"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      topics:
        type: select
        multiple: true
        required: true
        limit: 2
        options: {news: News, guide: Guide}
        default: [guide, news]
      audience:
        type: select
        multiple: true
        options: {all: Everyone}
      status:
        type: select
        options: {draft: Draft}
        default: draft
";
    let registry = Registry::from_yaml(yaml).unwrap();
    assert!(validate_registry(&registry).is_ok());
    for (from, to) in [
        ("[guide, news]", "[]"),
        ("[guide, news]", "[guide, guide]"),
        ("[guide, news]", "[missing]"),
        ("[guide, news]", "[true]"),
        ("[guide, news]", "guide"),
        ("limit: 2", "limit: 0"),
        ("limit: 2", "limit: 101"),
        ("options: {news: News, guide: Guide}", "options: {}"),
        ("default: draft", "default: [draft]"),
        ("default: draft", "limit: 2"),
    ] {
        let changed = Registry::from_yaml(&yaml.replace(from, to)).unwrap();
        assert!(validate_registry(&changed).is_err(), "{from:?} -> {to:?}");
    }

    let data = json!({"topics": ["guide", "news"], "audience": [], "status": "draft"});
    assert!(validate("articles", &data, &registry).is_ok());
    for (topics, path) in [
        (json!("guide"), "topics"),
        (json!([]), "topics"),
        (json!(null), "topics"),
        (json!(["news", "guide", "news"]), "topics"),
        (json!(["guide", "guide"]), "topics[1]"),
        (json!(["guide", "unknown"]), "topics[1]"),
        (json!([true]), "topics[0]"),
    ] {
        let error = validate("articles", &json!({"topics": topics}), &registry).unwrap_err();
        assert_eq!(error[0].path, path, "{topics}");
    }
}

#[test]
fn address_fields_validate_defaults_and_submitted_values() {
    let yaml = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      email:
        type: email
        default: "Editor+News@bücher.example"
      website:
        type: url
        required: true
        default: "HTTPS://Bücher.example/Kontakt"
"#;
    let registry = Registry::from_yaml(yaml).unwrap();
    assert!(validate_registry(&registry).is_ok());
    let invalid_defaults = yaml
        .replace("Editor+News@bücher.example", "Editor <editor@example.com>")
        .replace("HTTPS://Bücher.example/Kontakt", "ftp://example.com");
    let invalid_registry = Registry::from_yaml(&invalid_defaults).unwrap();
    let errors = validate_registry(&invalid_registry).unwrap_err();
    assert_eq!(
        errors
            .iter()
            .map(|error| error.path.as_str())
            .collect::<Vec<_>>(),
        ["articles.email", "articles.website"]
    );

    for email in [
        "",
        " Editor@example.com",
        "Editor <editor@example.com>",
        "a@example.com,b@example.com",
        "a..b@example.com",
        "a@-example.com",
        "a@exam%70le.com",
        "a@example.com\n",
        "éditeur@example.com",
    ] {
        let data = json!({"email": email, "website": "http://example.com"});
        let errors = validate("articles", &data, &registry).unwrap_err();
        assert_eq!(errors[0].path, "email", "{email:?}");
    }

    for website in [
        "",
        "example.com",
        "//example.com",
        "https:/example.com",
        "https:///example.com",
        "https://example.com:99999",
        "https://example.com\\path",
        "https://example.com/a b",
        "https://example.com/a%2",
        "https://example.com/a%zz",
        "ftp://example.com",
        "javascript:alert(1)",
    ] {
        let errors = validate("articles", &json!({"website": website}), &registry).unwrap_err();
        assert_eq!(errors[0].path, "website", "{website:?}");
    }

    for data in [
        json!({"website": "HTTP://[::1]:8080"}),
        json!({"website": "https://Bücher.example/Über?name=a%20b", "email": null}),
        json!({"website": "https://example.com", "email": "A.B+News@Bücher.example"}),
    ] {
        assert!(validate("articles", &data, &registry).is_ok(), "{data}");
    }
    for data in [json!({}), json!({"website": null}), json!({"website": 42})] {
        let errors = validate("articles", &data, &registry).unwrap_err();
        assert_eq!(errors[0].path, "website");
    }
}

#[test]
fn test_valid_document_passes() {
    let yaml = r"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
";
    let registry = Registry::from_yaml(yaml).unwrap();
    let data = json!({"title": "Hello"});
    assert!(validate("articles", &data, &registry).is_ok());
}

#[test]
fn test_missing_required_field_fails() {
    let yaml = r"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        required: true
";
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
    let yaml = r"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
        max_length: 5
";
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
    let yaml = r"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      title:
        type: text
";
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
    let yaml = r"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      views:
        type: integer
        min: 0
        max: 100
";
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

#[test]
fn table_field_options_are_checked_in_the_registry() {
    let yaml = |options: &str| {
        format!(
            "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      prices: {{type: table{options}}}\n"
        )
    };
    let registry = Registry::from_yaml(&yaml(
        ", cells: [text, image], header: both, max_rows: 100, max_columns: 20, caption: true",
    ))
    .unwrap();
    assert!(validate_registry(&registry).is_ok());
    for (options, path) in [
        (", cells: [link]", "prices.cells"),
        (", cells: [text, text]", "prices.cells"),
        (", max_rows: 0", "prices.max_rows"),
        (", max_columns: 21", "prices.max_columns"),
    ] {
        let errors = validate_registry(&Registry::from_yaml(&yaml(options)).unwrap()).unwrap_err();
        assert!(
            errors.iter().any(|error| error.path.ends_with(path)),
            "{options}: {errors:?}"
        );
    }
    for options in [", cells: [file]", ", header: top", ", rows: 3"] {
        assert!(Registry::from_yaml(&yaml(options)).is_err(), "{options}");
    }
}

#[test]
fn table_display_needs_a_collection_of_single_value_fields() {
    let yaml = |field: &str| {
        format!(
            "collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n      stops: {field}\n"
        )
    };
    let grid = "{type: collection, admin: {display: table}, fields: {port: {type: text}, minutes: {type: integer}, kind: {type: select, options: {a: A}}, next: {type: relation, to: pages}}}";
    assert!(validate_registry(&Registry::from_yaml(&yaml(grid)).unwrap()).is_ok());
    for field in [
        "{type: collection, admin: {display: table}, fields: {body: {type: richtext}}}",
        "{type: collection, admin: {display: table}, fields: {tags: {type: select, multiple: true, options: {a: A}}}}",
        "{type: text, admin: {display: table}}",
    ] {
        let errors = validate_registry(&Registry::from_yaml(&yaml(field)).unwrap()).unwrap_err();
        assert!(
            errors.iter().any(|error| error.path == "pages.stops.admin.display"),
            "{field}: {errors:?}"
        );
    }
    assert!(Registry::from_yaml(&yaml(
        "{type: collection, admin: {display: cards}, fields: {port: {type: text}}}"
    ))
    .is_err());
}

#[test]
fn admin_labels_help_and_visibility_are_checked() {
    let yaml = |fields: &str| {
        format!("collections:\n  pages:\n    name: Pages\n    singular_name: Page\n    fields:\n{fields}")
    };
    let valid = yaml(
        "      code: {type: text, admin: {label: Import code, help: Set by the importer., readonly: true}}\n      token: {type: text, admin: {hidden: true}}\n      rows:\n        type: collection\n        fields:\n          name: {type: text, admin: {label: Name, help: Shown in lists.}}\n",
    );
    assert!(validate_registry(&Registry::from_yaml(&valid).unwrap()).is_ok());
    for (fields, path) in [
        ("      a: {type: text, admin: {label: \" \"}}\n", "pages.a.admin.label"),
        (&format!("      a: {{type: text, admin: {{help: {}}}}}\n", "x".repeat(501)), "pages.a.admin.help"),
        ("      a: {type: text, admin: {hidden: true, readonly: true}}\n", "pages.a.admin.hidden"),
        (
            "      rows:\n        type: collection\n        fields:\n          name: {type: text, admin: {readonly: true}}\n",
            "pages.rows.name.admin.readonly",
        ),
    ] {
        let errors = validate_registry(&Registry::from_yaml(&yaml(fields)).unwrap()).unwrap_err();
        assert!(errors.iter().any(|error| error.path == path), "{fields}: {errors:?}");
    }
}

#[test]
fn editor_sections_and_layout_validate_options() {
    let valid = Registry::from_yaml(
        r"
collections:
  articles:
    name: Articles
    singular_name: Article
    admin:
      layout: sections
    fields:
      title: {type: text, required: true}
      slug: {type: slug, uses: title, admin: {section: Metadata, collapsible: true, collapsed: true}}
      summary: {type: textarea, admin: {section: Metadata}}
",
    )
    .unwrap();
    validate_registry(&valid).unwrap();
    assert_eq!(
        valid.collections["articles"]
            .admin
            .as_ref()
            .and_then(|a| a.layout),
        Some(schema::EditorLayout::Sections)
    );

    let invalid = Registry::from_yaml(
        r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      a: {type: text, admin: {collapsed: true}}
      b: {type: text, admin: {placement: sidebar, section: Details}}
      c: {type: text, admin: {section: "  "}}
"#,
    )
    .unwrap();
    let errors = validate_registry(&invalid).unwrap_err();
    let paths: Vec<_> = errors.iter().map(|error| error.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "articles.a.admin.collapsed",
            "articles.b.admin.section",
            "articles.c.admin.section",
        ]
    );
}
