use application::{publication_clock, ContentService};
use argon2::{
    password_hash::{rand_core::OsRng, PasswordHasher, SaltString},
    Argon2,
};
use async_graphql::{EmptySubscription, Schema};
use axum::{extract::State, http::HeaderMap, response::Html};
use schema::{BlockVariant, Field, FieldMap, Registry};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{env, error::Error, fs, path::PathBuf, sync::Arc};
use storage::Repository;

mod admin;
mod graphql;
use admin::{AdminCredentials, AppState};
use graphql::{MutationAccess, MutationRoot, QueryRoot};

pub type AppSchema = Schema<QueryRoot, MutationRoot, EmptySubscription>;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    let host = env::var("HOST").unwrap_or_else(|_| "0.0.0.0".to_string());
    let port = env::var("PORT").unwrap_or_else(|_| "3000".to_string());
    let database_url = env::var("DATABASE_URL").unwrap_or_else(|_| "./data/seder.db".to_string());
    if let Some(parent) = std::path::Path::new(&database_url).parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let repository: Arc<dyn Repository> =
        Arc::from(storage::create_repository(&database_url).await?);
    let schema_path = env::var("SCHEMA_PATH").unwrap_or_else(|_| "./contenttypes.yaml".to_string());
    let schema_yaml = fs::read_to_string(&schema_path)?;
    let registry = Arc::new(Registry::from_yaml(&schema_yaml)?);
    if let Err(errors) = schema::validate::validate_registry(&registry) {
        let details = errors
            .into_iter()
            .map(|error| format!("{}: {}", error.path, error.message))
            .collect::<Vec<_>>()
            .join("; ");
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("invalid content schema: {details}"),
        )
        .into());
    }
    check_schema_hash(
        repository.as_ref(),
        &registry,
        &schema_yaml,
        env::var("ACCEPT_SCHEMA_CHANGE").as_deref() == Ok("1"),
    )
    .await?;

    // Uploads are stored under MEDIA_PATH; MEDIA_MAX_BYTES caps one file (ADR 0049).
    let media_max_bytes = match env::var("MEDIA_MAX_BYTES") {
        Ok(value) => value
            .parse::<usize>()
            .ok()
            .filter(|bytes| (1..=100 * 1024 * 1024).contains(bytes))
            .ok_or("MEDIA_MAX_BYTES must be a byte count between 1 and 104857600")?,
        Err(_) => 20 * 1024 * 1024,
    };
    let media_path = env::var("MEDIA_PATH").unwrap_or_else(|_| "./data/media".to_string());
    // Image derivatives through embedded Murklet; MEDIA_PRESETS names a
    // TOML file of [presets.<name>] tables that replaces the defaults (ADR 0052).
    let presets = match env::var("MEDIA_PRESETS") {
        Ok(path) => std::fs::read_to_string(&path)
            .map_err(|error| format!("cannot read MEDIA_PRESETS file {path}: {error}"))?,
        Err(_) => application::media::DEFAULT_PRESETS.to_string(),
    };
    let media_store = application::media::MediaStore::new(media_path, media_max_bytes)
        .with_derivatives(&presets)?;
    let _media_sweep = media_store.spawn_eviction_sweep();
    let service =
        Arc::new(ContentService::new(registry.clone(), repository).with_media_store(media_store));
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(registry.clone())
        .data(service.clone())
        .finish();

    let admin_credentials = match (env::var("ADMIN_USERNAME"), env::var("ADMIN_PASSWORD")) {
        (Ok(username), Ok(password)) => {
            let password_hash = tokio::task::spawn_blocking(move || {
                let salt = SaltString::generate(&mut OsRng);
                Argon2::default()
                    .hash_password(password.as_bytes(), &salt)
                    .map(|hash| hash.to_string())
                    .map_err(|error| error.to_string())
            })
            .await
            .map_err(|error| format!("administrator password hashing task failed: {error}"))?
            .map_err(|error| format!("administrator password hashing failed: {error}"))?;
            Some(AdminCredentials {
                username,
                password_hash,
            })
        }
        (Err(_), Err(_)) => None,
        _ => {
            return Err(
                "ADMIN_USERNAME and ADMIN_PASSWORD must either both be set or both be absent"
                    .into(),
            )
        }
    };

    service.apply_due_schedules(publication_clock()?).await?;
    let scheduler = service.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            let result = async {
                scheduler.apply_due_schedules(publication_clock()?).await?;
                Ok::<_, Box<dyn Error + Send + Sync>>(())
            }
            .await;
            if let Err(error) = result {
                eprintln!("Publication scheduler: {error}");
            }
        }
    });

    let app_state = AppState::new(
        service,
        registry,
        graphql_schema,
        env::var("GRAPHQL_ADMIN_TOKEN")
            .ok()
            .filter(|token| !token.is_empty()),
        admin_credentials,
        PathBuf::from(
            env::var("TEMPLATE_PATH")
                .unwrap_or_else(|_| "./themes/default/templates/record.html".to_string()),
        ),
        env::var("COOKIE_SECURE")
            .map(|value| !matches!(value.as_str(), "0" | "false" | "no"))
            .unwrap_or(true),
    );

    let listener = tokio::net::TcpListener::bind(format!("{host}:{port}")).await?;
    println!("Seder listening on http://{host}:{port}");
    let catalogue_enabled = env::var("ENABLE_COMPONENT_CATALOGUE").as_deref() == Ok("1");
    axum::serve(listener, admin::auth_router(app_state, catalogue_enabled)).await?;
    Ok(())
}

async fn check_schema_hash(
    repository: &dyn Repository,
    registry: &Registry,
    schema_yaml: &str,
    accept_change: bool,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let mut hasher = Sha256::new();
    hasher.update(schema_yaml.as_bytes());
    let schema_hash = format!("{:x}", hasher.finalize());
    match repository.get_metadata("schema_hash").await? {
        Some(stored_hash) if stored_hash != schema_hash => {
            if !accept_change {
                return Err(format!(
                    "schema drift detected (stored {stored_hash}, current {schema_hash}); set ACCEPT_SCHEMA_CHANGE=1 to acknowledge"
                )
                .into());
            }
            check_stored_select_shapes(repository, registry).await?;
            repository.set_metadata("schema_hash", &schema_hash).await?;
        }
        Some(_) => {}
        None => repository.set_metadata("schema_hash", &schema_hash).await?,
    }
    Ok(())
}

async fn check_stored_select_shapes(
    repository: &dyn Repository,
    registry: &Registry,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    const PAGE_SIZE: usize = 100;
    for (record_type, definition) in registry
        .collections
        .iter()
        .chain(&registry.singletons)
        .chain(&registry.taxonomies)
        .chain(&registry.components)
    {
        for published in [false, true] {
            let mut offset = 0;
            loop {
                let records = if published {
                    repository
                        .list_published(record_type, PAGE_SIZE, offset)
                        .await?
                } else {
                    repository.list(record_type, PAGE_SIZE, offset).await?
                };
                for record in &records {
                    if let Some(path) = incompatible_select_path(&definition.fields, &record.data) {
                        let version = if published {
                            "published snapshot"
                        } else {
                            "current document"
                        };
                        return Err(format!(
                            "schema change requires a migration: {version} '{}' ({record_type}) has an incompatible select value at '{path}'",
                            record.id
                        ).into());
                    }
                }
                if records.len() < PAGE_SIZE {
                    break;
                }
                offset += records.len();
            }
        }
    }
    Ok(())
}

fn incompatible_select_path(fields: &FieldMap, data: &Value) -> Option<String> {
    fields.iter().find_map(|(name, field)| {
        let value = data.get(name)?;
        match field {
            Field::Select { multiple, .. }
                if !value.is_null()
                    && ((*multiple && !value.is_array()) || (!multiple && !value.is_string())) =>
            {
                Some(name.to_string())
            }
            Field::Set { fields, .. } => {
                incompatible_select_path(fields, value).map(|path| format!("{name}.{path}"))
            }
            Field::Collection { fields, .. } => {
                value
                    .as_array()?
                    .iter()
                    .enumerate()
                    .find_map(|(index, item)| {
                        incompatible_select_path(fields, item)
                            .map(|path| format!("{name}[{index}].{path}"))
                    })
            }
            Field::Block { blocks, .. } => {
                value
                    .as_array()?
                    .iter()
                    .enumerate()
                    .find_map(|(index, item)| {
                        let variant = item
                            .get("type")
                            .and_then(Value::as_str)
                            .and_then(|key| blocks.get(key))?;
                        let BlockVariant::Inline { fields } = variant else {
                            return None;
                        };
                        incompatible_select_path(fields, item.get("data")?)
                            .map(|path| format!("{name}[{index}].data.{path}"))
                    })
            }
            _ => None,
        }
    })
}

async fn graphql_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    request: async_graphql_axum::GraphQLRequest,
) -> async_graphql_axum::GraphQLResponse {
    let authorized = state
        .graphql_admin_token
        .as_deref()
        .zip(headers.get(axum::http::header::AUTHORIZATION))
        .and_then(|(expected, supplied)| supplied.to_str().ok().map(|value| (expected, value)))
        .is_some_and(|(expected, supplied)| {
            constant_time_equal(supplied.strip_prefix("Bearer ").unwrap_or(""), expected)
        });
    let request = request.into_inner().data(MutationAccess(authorized));
    state.graphql_schema.execute(request).await.into()
}

async fn graphql_playground() -> Html<String> {
    Html(async_graphql::http::playground_source(
        async_graphql::http::GraphQLPlaygroundConfig::new("/graphql"),
    ))
}

fn constant_time_equal(left: &str, right: &str) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.as_bytes()
        .iter()
        .zip(right.as_bytes())
        .fold(0_u8, |difference, (left, right)| {
            difference | (left ^ right)
        })
        == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use storage::{sqlite::SqliteRepository, CreateRecord, UpdateRecord};

    #[tokio::test]
    async fn schema_acknowledgement_checks_drafts_and_published_select_cardinality() {
        let repository = SqliteRepository::connect(":memory:").await.unwrap();
        let previous = r#"
collections:
  articles:
    name: Articles
    singular_name: Article
    fields:
      sections:
        type: collection
        fields:
          topic:
            type: select
            options: {news: News}
"#;
        let proposed = previous.replace("type: select", "type: select\n            multiple: true");
        let registry = Registry::from_yaml(previous).unwrap();
        let next_registry = Registry::from_yaml(&proposed).unwrap();
        check_schema_hash(&repository, &registry, previous, false)
            .await
            .unwrap();
        let old_hash = repository.get_metadata("schema_hash").await.unwrap();

        let record = repository
            .create(&CreateRecord {
                record_type: "articles".to_string(),
                data: json!({"sections": [{"topic":"news"}]}),
                locale: None,
                base_id: None,
            })
            .await
            .unwrap();
        assert!(repository.publish(&record.id).await.unwrap());
        let error = check_schema_hash(&repository, &next_registry, &proposed, true)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("current document"));
        assert!(error.to_string().contains("sections[0].topic"));
        assert_eq!(
            repository.get_metadata("schema_hash").await.unwrap(),
            old_hash
        );

        repository
            .update(
                &record.id,
                &UpdateRecord {
                    data: json!({"sections": [{"topic":["news"]}]}),
                },
            )
            .await
            .unwrap();
        let error = check_schema_hash(&repository, &next_registry, &proposed, true)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("published snapshot"));
        assert_eq!(
            repository.get_metadata("schema_hash").await.unwrap(),
            old_hash
        );

        assert!(repository.publish(&record.id).await.unwrap());
        check_schema_hash(&repository, &next_registry, &proposed, true)
            .await
            .unwrap();
        let error = check_schema_hash(&repository, &registry, previous, true)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("sections[0].topic"));
    }
}
