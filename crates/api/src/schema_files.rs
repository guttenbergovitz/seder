use data_encoding::HEXLOWER;
use indexmap::IndexMap;
use schema::Registry;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    error::Error,
    fs,
    path::{Path, PathBuf},
};

type BoxError = Box<dyn Error + Send + Sync>;

/// Order-preserving generic YAML node used solely when composing split schema
/// files via `imports:`, so field order in Admin forms is preserved without
/// pulling in a separate YAML AST crate.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum YamlValue {
    Null,
    Bool(bool),
    Int(i64),
    Uint(u64),
    Float(f64),
    String(String),
    Sequence(Vec<YamlValue>),
    Mapping(IndexMap<String, YamlValue>),
}

type Mapping = IndexMap<String, YamlValue>;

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
        HEXLOWER.encode(&digest.finalize())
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
    let yaml = serde_saphyr::to_string(&merged)?;
    let registry = crate::schema_change::parse_registry(&yaml)?;
    Ok(SchemaFiles { registry, files })
}

/// Deepest chain of imports a schema may nest, counting the entry file.
const MAX_IMPORT_DEPTH: usize = 64;
/// Most files one schema may load in total, across every branch of its imports.
const MAX_SCHEMA_FILES: usize = 512;

#[expect(clippy::too_many_lines, reason = "one linear flow over shared state")]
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
    if stack.len() >= MAX_IMPORT_DEPTH {
        return Err(format!(
            "Schema import chain is deeper than {MAX_IMPORT_DEPTH} files at {}",
            path.display()
        )
        .into());
    }
    if files.len() >= MAX_SCHEMA_FILES {
        return Err(format!(
            "A schema may load at most {MAX_SCHEMA_FILES} files; {} is one too many",
            path.display()
        )
        .into());
    }
    let disk = schema::read_document(path)
        .map_err(|error| format!("Cannot read schema {}: {error}", path.display()))?;
    let text = replacement
        .filter(|(selected, _)| *selected == path)
        .map_or(disk.as_str(), |(_, yaml)| yaml);
    let mut document: Mapping =
        schema::parse_yaml(text).map_err(|error| format!("{}: {error}", path.display()))?;
    let imports = document.shift_remove("imports");
    let imports: Vec<String> = match imports {
        Some(YamlValue::Sequence(items)) => items
            .into_iter()
            .map(|item| match item {
                YamlValue::String(s) => Ok(s),
                _ => Err(format!(
                    "{}: invalid imports: every import entry must be a string",
                    path.display()
                )),
            })
            .collect::<Result<Vec<_>, _>>()?,
        Some(_) => {
            return Err(format!(
                "{}: invalid imports: expected a list of file paths",
                path.display()
            )
            .into());
        }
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
        let section_name = section.as_str();
        if section_name == "webhooks" {
            let YamlValue::Sequence(items) = values else {
                return Err(
                    format!("{}: section 'webhooks' must be a list", path.display()).into(),
                );
            };
            let target = merged
                .entry(section)
                .or_insert_with(|| YamlValue::Sequence(Vec::new()));
            let YamlValue::Sequence(target) = target else {
                return Err("Invalid combined schema".into());
            };
            target.extend(items);
            continue;
        }
        if section_name == "locales" {
            if !matches!(values, YamlValue::Mapping(_)) {
                return Err(
                    format!("{}: section 'locales' must be a mapping", path.display()).into(),
                );
            }
            if merged.contains_key(&section) {
                return Err(format!("Duplicate locales in {}", path.display()).into());
            }
            merged.insert(section, values);
            continue;
        }
        if !matches!(
            section_name,
            "collections" | "singletons" | "taxonomies" | "components" | "forms" | "sources"
        ) {
            return Err(format!("{}: unknown section '{section_name}'", path.display()).into());
        }
        let YamlValue::Mapping(values) = values else {
            return Err(format!(
                "{}: section '{section_name}' must be a mapping",
                path.display()
            )
            .into());
        };
        let target = merged
            .entry(section.clone())
            .or_insert_with(|| YamlValue::Mapping(Mapping::new()));
        let YamlValue::Mapping(target) = target else {
            return Err("Invalid combined schema".into());
        };
        for (key, value) in values {
            let origin_key = (section_name.to_owned(), key.clone());
            if let Some(first) = origins.get(&origin_key) {
                return Err(format!(
                    "Duplicate {section_name}.{key} in {} and {}",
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

    /// A chain of a thousand imports, each file importing the next. Loading must stop with an
    /// error at a fixed depth, not walk the whole chain.
    #[test]
    fn an_import_chain_of_a_thousand_is_refused() {
        let directory = std::env::temp_dir().join(format!(
            "seder-chain-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).unwrap();
        for index in 0..1000 {
            let body = if index + 1 < 1000 {
                format!("imports: [f{}.yaml]\n", index + 1)
            } else {
                String::new()
            };
            fs::write(directory.join(format!("f{index}.yaml")), body).unwrap();
        }
        let result = load(&directory.join("f0.yaml"), None);
        let _ = fs::remove_dir_all(&directory);
        let error = match result {
            Ok(_) => panic!("a chain of a thousand imports must be refused"),
            Err(error) => error.to_string(),
        };
        assert!(error.contains("deeper"), "unexpected error: {error}");
    }

    /// An entry file over the document limit is refused, not read in part.
    #[test]
    fn an_entry_over_the_document_limit_is_refused() {
        let directory = std::env::temp_dir().join(format!(
            "seder-size-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).unwrap();
        let entry = directory.join("schema.yaml");
        fs::write(&entry, vec![b'#'; 17 * 1024 * 1024]).unwrap();
        let result = load(&entry, None);
        let _ = fs::remove_dir_all(&directory);
        let error = match result {
            Ok(_) => panic!("a 17 MiB entry must be refused"),
            Err(error) => error.to_string(),
        };
        assert!(error.contains("larger"), "unexpected error: {error}");
    }

    #[test]
    fn the_schema_version_is_stable_across_releases() {
        let files = SchemaFiles {
            registry: Registry::from_yaml("collections: {}\n").unwrap(),
            files: vec![(
                PathBuf::from("contenttypes.yaml"),
                "collections: {}\n".to_string(),
            )],
        };
        assert_eq!(
            files.version(),
            "d78987dfc980b499f32ebdb0b1d23fb784f57a3930a4b6331e2ad657b7027af7"
        );
    }
}
