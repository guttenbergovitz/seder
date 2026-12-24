//! Instance locale configuration, fallback chains and per-type localisation policies (ADR 0008, ADR 0037).

use crate::{
    validate::FieldError, BlockVariant, Field, FieldMap, RecordType, Registry, MEDIA_TYPE,
};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Instance-level locale configuration (ADR 0008, ADR 0037).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LocalesConfig {
    /// Default locale tag used when no locale is requested or as the final fallback.
    pub default: String,
    /// Ordered list of locale tags supported by the instance.
    pub supported: Vec<String>,
    /// Optional per-locale fallback lists consulted before the default locale.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub fallbacks: IndexMap<String, Vec<String>>,
}

impl LocalesConfig {
    /// Returns whether `locale` is declared in `supported`.
    #[must_use]
    pub fn is_supported(&self, locale: &str) -> bool {
        self.supported.iter().any(|item| item == locale)
    }

    /// Returns the ordered fallback chain for `locale` (excluding `locale` itself),
    /// following configured `fallbacks` and ending with `default` when distinct.
    #[must_use]
    pub fn fallback_chain<'a>(&'a self, locale: &str) -> Vec<&'a str> {
        let mut chain = Vec::new();
        let mut visited = HashSet::new();
        visited.insert(locale.to_string());

        let mut queue = Vec::new();
        if let Some(direct) = self.fallbacks.get(locale) {
            for target in direct {
                queue.push(target.as_str());
            }
        }

        let mut idx = 0;
        while idx < queue.len() {
            let current = queue[idx];
            idx += 1;
            if visited.contains(current) {
                continue;
            }
            if let Some(supported) = self.supported.iter().find(|item| item.as_str() == current) {
                visited.insert(supported.clone());
                chain.push(supported.as_str());
                if let Some(next_targets) = self.fallbacks.get(supported.as_str()) {
                    for next in next_targets {
                        if !visited.contains(next.as_str()) {
                            queue.push(next.as_str());
                        }
                    }
                }
            }
        }

        if !visited.contains(self.default.as_str()) {
            chain.push(self.default.as_str());
        }
        chain
    }

    /// Returns the ordered list of locales to consult when resolving `requested`
    /// under `policy`, starting with `requested` itself.
    #[must_use]
    pub fn candidate_locales<'a>(
        &'a self,
        requested: &'a str,
        policy: LocalisationFallback,
    ) -> Vec<&'a str> {
        let mut candidates = vec![requested];
        match policy {
            LocalisationFallback::None => {}
            LocalisationFallback::Default => {
                if requested != self.default {
                    candidates.push(self.default.as_str());
                }
            }
            LocalisationFallback::Chain => {
                candidates.extend(self.fallback_chain(requested));
            }
        }
        candidates
    }
}

/// How a content type handles localisation (ADR 0037).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LocalisationMode {
    /// One shared value per field across all locales (default).
    #[default]
    Shared,
    /// Fields marked `localized: true` use per-locale overlays (ADR 0008, ADR 0013).
    Fields,
    /// Each locale has a complete document edition with independent publication state.
    Document,
}

/// Fallback behaviour when a requested locale value or edition is missing (ADR 0037).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LocalisationFallback {
    /// Do not fall back to another locale.
    None,
    /// Fall back directly to the instance default locale.
    Default,
    /// Follow the configured locale fallback chain to the default locale.
    #[default]
    Chain,
}

/// Per-content-type localisation policy (ADR 0037).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LocalisationPolicy {
    /// Whether content is shared, field-localised or document-localised.
    #[serde(default)]
    pub mode: LocalisationMode,
    /// Editorial fallback when reading/editing drafts.
    #[serde(default = "LocalisationPolicy::default_fallback")]
    pub fallback: LocalisationFallback,
    /// Public delivery fallback when reading published content.
    #[serde(default = "LocalisationPolicy::default_public_fallback")]
    pub public_fallback: LocalisationFallback,
}

impl Default for LocalisationPolicy {
    fn default() -> Self {
        Self {
            mode: LocalisationMode::Shared,
            fallback: Self::default_fallback(),
            public_fallback: Self::default_public_fallback(),
        }
    }
}

impl LocalisationPolicy {
    fn default_fallback() -> LocalisationFallback {
        LocalisationFallback::Chain
    }

    fn default_public_fallback() -> LocalisationFallback {
        LocalisationFallback::None
    }
}

fn is_valid_locale_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 35
        && !tag.starts_with('-')
        && !tag.ends_with('-')
        && !tag.contains("--")
        && tag
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

pub(crate) fn validate_locales(config: &LocalesConfig, errors: &mut Vec<FieldError>) {
    if !is_valid_locale_tag(&config.default) {
        errors.push(FieldError {
            path: "locales.default".to_owned(),
            message: format!("'{}' is not a valid locale tag", config.default),
        });
    }
    if config.supported.is_empty() {
        errors.push(FieldError {
            path: "locales.supported".to_owned(),
            message: "supported locales must not be empty".to_owned(),
        });
        return;
    }

    let mut seen = HashSet::new();
    for (index, locale) in config.supported.iter().enumerate() {
        if !is_valid_locale_tag(locale) {
            errors.push(FieldError {
                path: format!("locales.supported[{index}]"),
                message: format!("'{locale}' is not a valid locale tag"),
            });
        }
        if !seen.insert(locale.as_str()) {
            errors.push(FieldError {
                path: format!("locales.supported[{index}]"),
                message: format!("duplicate supported locale '{locale}'"),
            });
        }
    }

    if !config.is_supported(&config.default) {
        errors.push(FieldError {
            path: "locales.default".to_owned(),
            message: format!(
                "default locale '{}' must appear in locales.supported",
                config.default
            ),
        });
    }

    for (source, targets) in &config.fallbacks {
        if !config.is_supported(source) {
            errors.push(FieldError {
                path: format!("locales.fallbacks.{source}"),
                message: format!("fallback source '{source}' is not in locales.supported"),
            });
        }
        let mut target_seen = HashSet::new();
        for (index, target) in targets.iter().enumerate() {
            if !config.is_supported(target) {
                errors.push(FieldError {
                    path: format!("locales.fallbacks.{source}[{index}]"),
                    message: format!("fallback target '{target}' is not in locales.supported"),
                });
            }
            if target == source {
                errors.push(FieldError {
                    path: format!("locales.fallbacks.{source}[{index}]"),
                    message: format!("locale '{source}' cannot fall back to itself"),
                });
            }
            if !target_seen.insert(target.as_str()) {
                errors.push(FieldError {
                    path: format!("locales.fallbacks.{source}[{index}]"),
                    message: format!("duplicate fallback target '{target}'"),
                });
            }
        }
    }

    // Detect cycles in the fallback graph.
    for start in config.fallbacks.keys() {
        let mut visiting = HashSet::new();
        if has_fallback_cycle(start, &config.fallbacks, &mut visiting) {
            errors.push(FieldError {
                path: format!("locales.fallbacks.{start}"),
                message: format!("fallback chain for '{start}' contains a cycle"),
            });
        }
    }
}

fn has_fallback_cycle<'a>(
    current: &'a str,
    fallbacks: &'a IndexMap<String, Vec<String>>,
    visiting: &mut HashSet<&'a str>,
) -> bool {
    if !visiting.insert(current) {
        return true;
    }
    if let Some(targets) = fallbacks.get(current) {
        for target in targets {
            if has_fallback_cycle(target.as_str(), fallbacks, visiting) {
                return true;
            }
        }
    }
    visiting.remove(current);
    false
}

pub(crate) fn validate_type_policy(
    registry: &Registry,
    record_type: &str,
    definition: &RecordType,
    errors: &mut Vec<FieldError>,
) {
    let policy = definition.localisation_policy();
    if record_type == MEDIA_TYPE && policy.mode != LocalisationMode::Shared {
        errors.push(FieldError {
            path: format!("{record_type}.localisation"),
            message: "built-in media type must remain shared".to_owned(),
        });
    }

    if policy.mode != LocalisationMode::Shared && registry.locales.is_none() {
        errors.push(FieldError {
            path: format!("{record_type}.localisation"),
            message: "localisation mode requires top-level 'locales' configuration".to_owned(),
        });
    }

    let mut localized_count = 0usize;
    for (field_name, field) in &definition.fields {
        let field_path = format!("{record_type}.{field_name}");
        if field.is_localized() {
            localized_count += 1;
            match policy.mode {
                LocalisationMode::Shared => {
                    errors.push(FieldError {
                        path: field_path.clone(),
                        message: "localized field requires localisation.mode: fields".to_owned(),
                    });
                }
                LocalisationMode::Document => {
                    errors.push(FieldError {
                        path: field_path.clone(),
                        message:
                            "individual localized fields are not used in localisation.mode: document"
                                .to_owned(),
                    });
                }
                LocalisationMode::Fields => {
                    if matches!(
                        field,
                        Field::Relation { .. } | Field::File(_) | Field::Image(_)
                    ) {
                        errors.push(FieldError {
                            path: field_path.clone(),
                            message:
                                "relation, file and image fields cannot declare localized: true"
                                    .to_owned(),
                        });
                    }
                }
            }
        }
        reject_nested_localized(&field_path, field, errors);
    }

    if policy.mode == LocalisationMode::Fields && localized_count == 0 {
        errors.push(FieldError {
            path: format!("{record_type}.localisation"),
            message: "localisation.mode: fields requires at least one top-level localized field"
                .to_owned(),
        });
    }
}

fn reject_nested_localized(path: &str, field: &Field, errors: &mut Vec<FieldError>) {
    match field {
        Field::Set { fields, .. } | Field::Collection { fields, .. } => {
            reject_nested_localized_map(path, fields, errors);
        }
        Field::Block { blocks, .. } => {
            for (variant, definition) in blocks {
                if let BlockVariant::Inline { fields } = definition {
                    reject_nested_localized_map(&format!("{path}.{variant}"), fields, errors);
                }
            }
        }
        _ => {}
    }
}

fn reject_nested_localized_map(path: &str, fields: &FieldMap, errors: &mut Vec<FieldError>) {
    for (name, field) in fields {
        let nested_path = format!("{path}.{name}");
        if field.is_localized() {
            errors.push(FieldError {
                path: nested_path.clone(),
                message: "nested fields cannot declare localized: true; localise the enclosing structural field instead".to_owned(),
            });
        }
        reject_nested_localized(&nested_path, field, errors);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate::validate_registry;

    #[test]
    fn fallback_chain_follows_configured_order_and_appends_default() {
        let yaml = r"
locales:
  default: en
  supported: [en, pt, pt-BR, pl]
  fallbacks:
    pt-BR: [pt]
collections:
  articles:
    name: Articles
    singular_name: Article
    localisation:
      mode: fields
      fallback: chain
      public_fallback: default
    fields:
      title: {type: text, required: true, localized: true}
      slug: {type: slug, uses: title, localized: true}
      views: {type: integer, default: 0}
";
        let registry = Registry::from_yaml(yaml).unwrap();
        assert!(validate_registry(&registry).is_ok());
        let locales = registry.locales.as_ref().unwrap();
        assert_eq!(locales.fallback_chain("pt-BR"), vec!["pt", "en"]);
        assert_eq!(locales.fallback_chain("pl"), vec!["en"]);
        assert_eq!(locales.fallback_chain("en"), Vec::<&str>::new());
        assert_eq!(
            locales.candidate_locales("pt-BR", LocalisationFallback::None),
            vec!["pt-BR"]
        );
        assert_eq!(
            locales.candidate_locales("pt-BR", LocalisationFallback::Default),
            vec!["pt-BR", "en"]
        );
        assert_eq!(
            locales.candidate_locales("pt-BR", LocalisationFallback::Chain),
            vec!["pt-BR", "pt", "en"]
        );
    }

    #[test]
    fn rejects_invalid_locales_and_policy_combinations() {
        let yaml = r"
locales:
  default: fr
  supported: [en, pl]
  fallbacks:
    pl: [en]
    en: [pl]
collections:
  broken_fields:
    name: Broken
    singular_name: Broken
    localisation:
      mode: fields
    fields:
      title: {type: text}
      hero: {type: image, localized: true}
  broken_doc:
    name: Doc
    singular_name: Doc
    localisation:
      mode: document
    fields:
      title: {type: text, localized: true}
  broken_nested:
    name: Nested
    singular_name: Nested
    localisation:
      mode: fields
    fields:
      meta:
        type: set
        localized: true
        fields:
          heading: {type: text, localized: true}
";
        let registry = Registry::from_yaml(yaml).unwrap();
        let errors = validate_registry(&registry).unwrap_err();
        let paths: Vec<&str> = errors.iter().map(|e| e.path.as_str()).collect();
        assert!(paths.contains(&"locales.default"), "{errors:?}");
        assert!(paths.contains(&"locales.fallbacks.pl"), "{errors:?}");
        assert!(paths.contains(&"broken_fields.hero"), "{errors:?}");
        assert!(paths.contains(&"broken_doc.title"), "{errors:?}");
        assert!(paths.contains(&"broken_nested.meta.heading"), "{errors:?}");
    }

    #[test]
    fn rejects_localised_mode_without_top_level_locales() {
        let yaml = r"
collections:
  pages:
    name: Pages
    singular_name: Page
    localisation:
      mode: document
    fields:
      title: {type: text, required: true}
";
        let registry = Registry::from_yaml(yaml).unwrap();
        let errors = validate_registry(&registry).unwrap_err();
        assert!(
            errors
                .iter()
                .any(|e| e.path == "pages.localisation" && e.message.contains("locales")),
            "{errors:?}"
        );
    }
}
