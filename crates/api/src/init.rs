//! Starter project scaffolding for `seder init` (seder-aze.10).

use std::{error::Error, fs, path::Path};

pub const STARTER_SCHEMA: &str = r#"# Starter Seder content schema.
# Run `seder schema-plan` before applying breaking edits to existing data.

locales:
  default: en
  supported: [en, pl]
  fallbacks:
    pl: [en]

collections:
  pages:
    name: Pages
    singular_name: Page
    label: title
    localisation:
      mode: document
      fallback: chain
      public_fallback: none
    fields:
      title:
        type: text
        required: true
        max_length: 160
      slug:
        type: slug
        uses: title
      summary:
        type: textarea
        max_length: 400
      body:
        type: richtext

  articles:
    name: Articles
    singular_name: Article
    label: title
    taxonomies: [topics]
    admin:
      layout: tabs
    localisation:
      mode: fields
      fallback: chain
      public_fallback: chain
    fields:
      title:
        type: text
        required: true
        localized: true
        searchable: true
        max_length: 160
      body:
        type: richtext
        localized: true
        searchable: true
      slug:
        type: slug
        uses: title
        localized: true
        searchable: true
        admin: {section: Summary & URL, collapsible: true, collapsed: true}
      excerpt:
        type: textarea
        localized: true
        searchable: true
        max_length: 400
        admin: {section: Summary & URL}
      cover:
        type: image
        admin: {placement: sidebar}

taxonomies:
  topics:
    name: Topics
    singular_name: Topic
    label: name
    fields:
      name:
        type: text
        required: true
        max_length: 80
      slug:
        type: slug
        uses: name

singletons:
  site:
    name: Site settings
    singular_name: Site settings
    label: name
    localisation:
      mode: fields
      fallback: default
      public_fallback: default
    fields:
      name:
        type: text
        required: true
        max_length: 120
      tagline:
        type: text
        localized: true
        max_length: 200
"#;

pub const STARTER_ENV_EXAMPLE: &str = r#"# Copy to .env (or export in your process manager) before starting Seder.
HOST=127.0.0.1
PORT=3000

# SQLite is the default. Use postgres:// or postgresql:// for PostgreSQL.
DATABASE_URL=./data/seder.db
MEDIA_PATH=./data/media
SCHEMA_PATH=./contenttypes.yaml

# Headless-first mode: disable legacy public HTML routes.
ENABLE_PUBLIC_HTML=0

# Local development only (omit in production behind HTTPS).
COOKIE_SECURE=0

# First-run administrator bootstrap (used only when the user store is empty).
ADMIN_USERNAME=admin
ADMIN_PASSWORD=change-this-password
"#;

pub const STARTER_README: &str = r#"# Seder CMS starter project

This project was scaffolded with `seder init`. No Node.js or frontend build
step is required to run Seder — admin assets are embedded in the binary.

## Quick start

1. Copy `.env.example` to `.env` and set a strong `ADMIN_PASSWORD`.
2. Export the variables and start Seder:

```sh
set -a; source .env; set +a
seder
```

3. Open `http://127.0.0.1:3000/admin` and sign in.
4. Create an API bearer token under **Settings → Users** to write via `/api/v1`
   or `/graphql`.
5. Public published content is served at:
   - `GET http://127.0.0.1:3000/api/v1/content/articles`
   - `GET http://127.0.0.1:3000/api/v1/singletons/site`
   - `POST http://127.0.0.1:3000/graphql`

## Operations

- Dry-run schema changes before restarting: `seder schema-plan`
- Recover administrator access: `RECOVERY_PASSWORD=... seder reset-admin <username>`
- Back up `./data/seder.db` and `./data/media` together (`./data/media/cache`
  is rebuildable and can be excluded).
"#;

/// Scaffolds a runnable self-hosted Seder project in `target_dir`.
/// Refuses to overwrite any file it would write (schema, `.env.example`, README) unless
/// `force` is true, so an existing README or environment file is never lost silently.
pub fn scaffold(target_dir: &Path, force: bool) -> Result<(), Box<dyn Error + Send + Sync>> {
    let schema_file = target_dir.join("contenttypes.yaml");
    if !force {
        for path in [
            schema_file.clone(),
            target_dir.join(".env.example"),
            target_dir.join("README.md"),
        ] {
            if path.exists() {
                return Err(format!(
                    "'{}' already exists; pass --force to overwrite",
                    path.display()
                )
                .into());
            }
        }
    }

    fs::create_dir_all(target_dir.join("data").join("media"))?;
    fs::write(&schema_file, STARTER_SCHEMA)?;
    fs::write(target_dir.join(".env.example"), STARTER_ENV_EXAMPLE)?;
    fs::write(target_dir.join("README.md"), STARTER_README)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use schema::{validate::validate_registry, Registry};

    #[test]
    fn starter_schema_is_valid_and_scaffold_respects_force() {
        let registry = Registry::from_yaml(STARTER_SCHEMA).unwrap();
        validate_registry(&registry).unwrap();

        let dir = std::env::temp_dir().join(format!("seder-init-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        scaffold(&dir, false).unwrap();
        // The scaffold must load through the same path the server uses (seder-67p).
        let loaded = crate::schema_files::load(&dir.join("contenttypes.yaml"), None).unwrap();
        assert!(loaded.registry.locales.is_some());
        assert!(dir.join("contenttypes.yaml").is_file());
        assert!(dir.join(".env.example").is_file());
        assert!(dir.join("README.md").is_file());
        assert!(dir.join("data").join("media").is_dir());

        // Second run without --force refuses to overwrite.
        let err = scaffold(&dir, false).unwrap_err();
        assert!(err.to_string().contains("--force"), "{err}");

        // With --force it succeeds.
        scaffold(&dir, true).unwrap();

        let _ = fs::remove_dir_all(&dir);
    }
}
