use crate::{Field, Registry};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FieldError {
    pub path: String,
    pub message: String,
}

pub fn validate(
    type_key: &str,
    data: &Value,
    registry: &Registry,
) -> Result<(), Vec<FieldError>> {
    let record_type = registry
        .get_type(type_key)
        .ok_or_else(|| vec![FieldError {
            path: String::new(),
            message: format!("unknown type: {}", type_key),
        }])?;

    let obj = data.as_object().ok_or_else(|| vec![FieldError {
        path: String::new(),
        message: "expected object".to_string(),
    }])?;

    let mut errors = Vec::new();

    // Check for unknown fields
    for key in obj.keys() {
        if !record_type.fields.contains_key(key) {
            errors.push(FieldError {
                path: key.clone(),
                message: "unknown field".to_string(),
            });
        }
    }

    // Validate each defined field
    for (field_name, field_def) in &record_type.fields {
        let value = obj.get(field_name);
        validate_field(field_name, field_def, value, &mut errors);
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn validate_field(
    path: &str,
    field: &Field,
    value: Option<&Value>,
    errors: &mut Vec<FieldError>,
) {
    match value {
        None | Some(Value::Null) => {
            if field.is_required() {
                errors.push(FieldError {
                    path: path.to_string(),
                    message: "required field missing".to_string(),
                });
            }
        }
        Some(val) => match field {
            Field::Text { max_length, .. } => {
                if let Some(s) = val.as_str() {
                    if let Some(max) = max_length {
                        if s.len() > *max {
                            errors.push(FieldError {
                                path: path.to_string(),
                                message: format!("max_length {} exceeded", max),
                            });
                        }
                    }
                } else {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "expected string".to_string(),
                    });
                }
            }
            Field::Integer { min, max, .. } => {
                if let Some(n) = val.as_i64() {
                    if let Some(min_val) = min {
                        if n < *min_val {
                            errors.push(FieldError {
                                path: path.to_string(),
                                message: format!("value {} below min {}", n, min_val),
                            });
                        }
                    }
                    if let Some(max_val) = max {
                        if n > *max_val {
                            errors.push(FieldError {
                                path: path.to_string(),
                                message: format!("value {} above max {}", n, max_val),
                            });
                        }
                    }
                } else {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "expected integer".to_string(),
                    });
                }
            }
            Field::Boolean { .. } => {
                if !val.is_boolean() {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "expected boolean".to_string(),
                    });
                }
            }
            Field::Set { fields, .. } => {
                if let Some(obj) = val.as_object() {
                    // Check unknown fields in set
                    for key in obj.keys() {
                        if !fields.contains_key(key) {
                            errors.push(FieldError {
                                path: format!("{}.{}", path, key),
                                message: "unknown field".to_string(),
                            });
                        }
                    }
                    // Validate nested fields
                    for (nested_name, nested_field) in fields {
                        let nested_path = format!("{}.{}", path, nested_name);
                        let nested_value = obj.get(nested_name);
                        validate_field(&nested_path, nested_field, nested_value, errors);
                    }
                } else {
                    errors.push(FieldError {
                        path: path.to_string(),
                        message: "expected object".to_string(),
                    });
                }
            }
            Field::Relation { multiple, .. } => {
                if *multiple {
                    // Array of reference IDs
                    if let Some(arr) = val.as_array() {
                        for (i, item) in arr.iter().enumerate() {
                            if !item.is_string() {
                                errors.push(FieldError {
                                    path: format!("{}[{}]", path, i),
                                    message: "expected string (reference ID)".to_string(),
                                });
                            }
                        }
                    } else {
                        errors.push(FieldError {
                            path: path.to_string(),
                            message: "expected array of references".to_string(),
                        });
                    }
                } else {
                    // Single reference ID
                    if !val.is_string() {
                        errors.push(FieldError {
                            path: path.to_string(),
                            message: "expected string (reference ID)".to_string(),
                        });
                    }
                }
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_valid_document() {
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
      views:
        type: integer
        min: 0
"#;
        let registry = Registry::from_yaml(yaml).unwrap();
        let data = json!({
            "title": "Hello",
            "published": false,
            "views": 0
        });

        let result = validate("articles", &data, &registry);
        assert!(result.is_ok());
    }

    #[test]
    fn test_missing_required() {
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
    fn test_max_length_exceeded() {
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
    fn test_unknown_field() {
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
}
