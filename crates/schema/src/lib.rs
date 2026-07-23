use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

pub mod validate;

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    #[serde(default)]
    pub collections: IndexMap<String, RecordType>,
    #[serde(default)]
    pub singletons: IndexMap<String, RecordType>,
    #[serde(default)]
    pub taxonomies: IndexMap<String, RecordType>,
}

impl Registry {
    pub fn from_yaml(yaml: &str) -> Result<Self, serde_yaml::Error> {
        serde_yaml::from_str(yaml)
    }

    pub fn get_type(&self, type_key: &str) -> Option<&RecordType> {
        self.collections
            .get(type_key)
            .or_else(|| self.singletons.get(type_key))
            .or_else(|| self.taxonomies.get(type_key))
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecordType {
    pub name: String,
    pub singular_name: String,
    pub fields: IndexMap<String, Field>,
    #[serde(default)]
    pub taxonomies: Vec<String>,
    #[serde(default)]
    pub versioning: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
#[serde(deny_unknown_fields)]
pub enum Field {
    Text {
        #[serde(default)]
        required: bool,
        #[serde(default)]
        max_length: Option<usize>,
        #[serde(default)]
        default: Option<String>,
    },
    Integer {
        #[serde(default)]
        required: bool,
        #[serde(default)]
        min: Option<i64>,
        #[serde(default)]
        max: Option<i64>,
        #[serde(default)]
        default: Option<i64>,
    },
    Boolean {
        #[serde(default)]
        required: bool,
        #[serde(default)]
        default: Option<bool>,
    },
    Set {
        #[serde(default)]
        required: bool,
        fields: IndexMap<String, Field>,
    },
    Relation {
        #[serde(default)]
        required: bool,
        to: String,
        #[serde(default)]
        multiple: bool,
    },
}

impl Field {
    pub fn is_required(&self) -> bool {
        match self {
            Field::Text { required, .. } => *required,
            Field::Integer { required, .. } => *required,
            Field::Boolean { required, .. } => *required,
            Field::Set { required, .. } => *required,
            Field::Relation { required, .. } => *required,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_minimal_schema() {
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
        let registry = Registry::from_yaml(yaml).unwrap();
        assert_eq!(registry.collections.len(), 1);

        let article = registry.collections.get("articles").unwrap();
        assert_eq!(article.name, "Articles");
        assert_eq!(article.fields.len(), 3);
    }
}
