use application::ContentService;
use argon2::{
    password_hash::{rand_core::OsRng, PasswordHasher, SaltString},
    Argon2,
};
use async_graphql::{EmptySubscription, Schema};
use axum::{extract::State, http::HeaderMap, response::Html};
use schema::Registry;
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
    check_schema_hash(&repository, &schema_yaml).await?;

    let service = Arc::new(ContentService::new(registry.clone(), repository));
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
    repository: &Arc<dyn Repository>,
    schema_yaml: &str,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let mut hasher = Sha256::new();
    hasher.update(schema_yaml.as_bytes());
    let schema_hash = format!("{:x}", hasher.finalize());
    match repository.get_metadata("schema_hash").await? {
        Some(stored_hash) if stored_hash != schema_hash => {
            if env::var("ACCEPT_SCHEMA_CHANGE").as_deref() != Ok("1") {
                return Err(format!(
                    "schema drift detected (stored {stored_hash}, current {schema_hash}); set ACCEPT_SCHEMA_CHANGE=1 to acknowledge"
                )
                .into());
            }
            repository.set_metadata("schema_hash", &schema_hash).await?;
        }
        Some(_) => {}
        None => repository.set_metadata("schema_hash", &schema_hash).await?,
    }
    Ok(())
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
