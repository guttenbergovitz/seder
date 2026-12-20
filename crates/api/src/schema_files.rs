use schema::Registry;
use serde_yaml::{Mapping, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    error::Error,
    fs,
    path::{Path, PathBuf},
};

type BoxError = Box<dyn Error + Send + Sync>;

pub struct SchemaFiles {
    pub registry: Registry,
    pub files: Vec<(PathBuf, String)>,
}

impl SchemaFiles {
    pub fn version(&self) -> String {
        let mut digest = Sha256::new();
        for (path, content) in &self.files {
            let path = path.to_string_lossy();
            digest.update((path.len() as u64).to_be_bytes());
            digest.update(path.as_bytes());
            digest.update((content.len() as u64).to_be_bytes());
            digest.update(content.as_bytes());
        }
        format!("{:x}", digest.finalize())
    }
}

pub fn load(entry: &Path, replacement: Option<(&Path, &str)>) -> Result<SchemaFiles, BoxError> {
    let entry = fs::canonicalize(entry)
        .map_err(|error| format!("Cannot open schema {}: {error}", entry.display()))?;
    // Imports stay inside the directory of the entry file, after symlinks are resolved.
    let root = entry
        .parent()
        .ok_or("Schema path has no parent")?
        .to_path_buf();
    let mut files = Vec::new();
    let mut merged = Mapping::new();
    let mut origins = HashMap::new();
    visit(
        &entry,
        &root,
        replacement,
        &mut Vec::new(),
        &mut files,
        &mut merged,
        &mut origins,
    )?;
    let yaml = serde_yaml::to_string(&merged)?;
    let registry = crate::schema_change::parse_registry(&yaml)?;
    Ok(SchemaFiles { registry, files })
}

fn visit(
    path: &Path,
    root: &Path,
    replacement: Option<(&Path, &str)>,
    stack: &mut Vec<PathBuf>,
    files: &mut Vec<(PathBuf, String)>,
    merged: &mut Mapping,
    origins: &mut HashMap<(String, String), PathBuf>,
) -> Result<(), BoxError> {
    if stack.iter().any(|item| item == path) {
        return Err(format!("Schema import cycle at {}", path.display()).into());
    }
    if files.iter().any(|(item, _)| item == path) {
        return Err(format!("Schema file imported more than once: {}", path.display()).into());
    }
    let disk = schema::read_document(path)
        .map_err(|error| format!("Cannot read schema {}: {error}", path.display()))?;
    let text = replacement
        .filter(|(selected, _)| *selected == path)
        .map_or(disk.as_str(), |(_, yaml)| yaml);
    let mut document: Mapping =
        schema::parse_yaml(text).map_err(|error| format!("{}: {error}", path.display()))?;
    let imports = document.remove(Value::String("imports".to_owned()));
    let imports: Vec<String> = match imports {
        Some(value) => serde_yaml::from_value(value)
            .map_err(|error| format!("{}: invalid imports: {error}", path.display()))?,
        None => Vec::new(),
    };
    files.push((path.to_owned(), disk));
    stack.push(path.to_owned());
    for import in imports {
        let relative = Path::new(&import);
        if relative.is_absolute() {
            return Err(format!("{}: import must be relative: {import}", path.display()).into());
        }
        let parent = path.parent().ok_or("Schema path has no parent")?;
        let imported = fs::canonicalize(parent.join(relative))
            .map_err(|error| format!("{}: cannot import {import}: {error}", path.display()))?;
        if !imported.starts_with(root) {
            return Err(format!(
                "{}: import {import} is outside the schema directory",
                path.display()
            )
            .into());
        }
        visit(&imported, root, replacement, stack, files, merged, origins)?;
    }
    stack.pop();
    for (section, values) in document {
        let section_name = section
            .as_str()
            .ok_or_else(|| format!("{}: section must be a string", path.display()))?;
        if section_name == "webhooks" {
            let Value::Sequence(items) = values else {
                return Err(
                    format!("{}: section 'webhooks' must be a list", path.display()).into(),
                );
            };
            let target = merged
                .entry(section.clone())
                .or_insert_with(|| Value::Sequence(Vec::new()));
            let Value::Sequence(target) = target else {
                return Err("Invalid combined schema".into());
            };
            target.extend(items);
            continue;
        }
        if section_name == "locales" {
            if !values.is_mapping() {
                return Err(
                    format!("{}: section 'locales' must be a mapping", path.display()).into(),
                );
            }
            if merged.contains_key(&section) {
                return Err(format!("Duplicate locales in {}", path.display()).into());
            }
            merged.insert(section.clone(), values);
            continue;
        }
        if !matches!(
            section_name,
            "collections" | "singletons" | "taxonomies" | "components" | "forms"
        ) {
            return Err(format!("{}: unknown section '{section_name}'", path.display()).into());
        }
        let Value::Mapping(values) = values else {
            return Err(format!(
                "{}: section '{section_name}' must be a mapping",
                path.display()
            )
            .into());
        };
        let target = merged
            .entry(section.clone())
            .or_insert_with(|| Value::Mapping(Mapping::new()));
        let Value::Mapping(target) = target else {
            return Err("Invalid combined schema".into());
        };
        for (key, value) in values {
            let name = key
                .as_str()
                .ok_or_else(|| format!("{}: type key must be a string", path.display()))?;
            let origin_key = (section_name.to_owned(), name.to_owned());
            if let Some(first) = origins.get(&origin_key) {
                return Err(format!(
                    "Duplicate {section_name}.{name} in {} and {}",
                    first.display(),
                    path.display()
                )
                .into());
            }
            origins.insert(origin_key, path.to_owned());
            target.insert(key, value);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn imports_compose_validate_and_report_conflicts() {
        let directory = std::env::temp_dir().join(format!(
            "seder-import-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(directory.join("models")).unwrap();
        let entry = directory.join("schema.yaml");
        let articles = directory.join("models/articles.yaml");
        let topics = directory.join("models/topics.yaml");
        fs::write(
            &entry,
            "imports: [models/articles.yaml, models/topics.yaml]\n",
        )
        .unwrap();
        fs::write(&articles, "collections:\n  articles:\n    name: Articles\n    singular_name: Article\n    fields:\n      topic: {type: relation, to: topics}\n").unwrap();
        fs::write(&topics, "taxonomies:\n  topics:\n    name: Topics\n    singular_name: Topic\n    fields:\n      name: {type: text}\n").unwrap();
        let composed = load(&entry, None).unwrap();
        assert_eq!(composed.files.len(), 3);
        assert!(composed.registry.get_type("articles").is_some());
        assert!(composed.registry.get_type("topics").is_some());
        let initial = composed.version();
        fs::write(&topics, "taxonomies:\n  topics:\n    name: Subjects\n    singular_name: Topic\n    fields:\n      name: {type: text}\n").unwrap();
        assert_ne!(load(&entry, None).unwrap().version(), initial);
        fs::write(&topics, "imports: [../schema.yaml]\n").unwrap();
        assert!(load(&entry, None)
            .err()
            .unwrap()
            .to_string()
            .contains("cycle"));
        fs::write(&topics, fs::read_to_string(&articles).unwrap()).unwrap();
        let error = load(&entry, None).err().unwrap().to_string();
        assert!(error.contains("Duplicate collections.articles"));
        assert!(error.contains("articles.yaml") && error.contains("topics.yaml"));
        fs::remove_file(&topics).unwrap();
        assert!(load(&entry, None)
            .err()
            .unwrap()
            .to_string()
            .contains("topics.yaml"));
        // Imports outside the schema directory are refused, also through a symlink.
        let outside_name = format!("outside-{}.yaml", std::process::id());
        let outside = directory.parent().unwrap().join(&outside_name);
        fs::write(&outside, "taxonomies: {}\n").unwrap();
        fs::write(&entry, format!("imports: [../{outside_name}]\n")).unwrap();
        let escape = load(&entry, None).err().unwrap().to_string();
        assert!(escape.contains("outside the schema directory"), "{escape}");
        fs::write(&entry, "imports: [models/link.yaml]\n").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, directory.join("models/link.yaml")).unwrap();
            let linked = load(&entry, None).err().unwrap().to_string();
            assert!(linked.contains("outside the schema directory"), "{linked}");
        }
        fs::remove_file(&outside).unwrap();
        // Locales are a single top-level mapping, defined once.
        fs::write(&topics, "locales: {default: en, supported: [en]}\n").unwrap();
        fs::write(&articles, "locales: {default: en, supported: [en]}\n").unwrap();
        fs::write(
            &entry,
            "imports: [models/articles.yaml, models/topics.yaml]\n",
        )
        .unwrap();
        let error = load(&entry, None).err().unwrap().to_string();
        assert!(error.contains("Duplicate locales"), "{error}");
        fs::remove_dir_all(directory).unwrap();
    }
}
