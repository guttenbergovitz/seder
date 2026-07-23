use axum::{routing::get, Json, Router};
use serde_json::{json, Value};
use std::{env, sync::Arc};
use async_graphql::{EmptySubscription, Schema};
use schema::Registry;
use storage::{Repository, sqlite::SqliteRepository};

mod graphql;
use graphql::{MutationRoot, QueryRoot};

#[tokio::main]
async fn main() {
    // Load config from env
    let host = env::var("HOST").unwrap_or_else(|_| "0.0.0.0".to_string());
    let port = env::var("PORT").unwrap_or_else(|_| "3000".to_string());
    let db_path = env::var("DATABASE_URL").unwrap_or_else(|_| "./data/seder.db".to_string());

    // Ensure data directory exists
    if let Some(parent) = std::path::Path::new(&db_path).parent() {
        std::fs::create_dir_all(parent).expect("Failed to create data directory");
    }

    // Connect to SQLite
    let conn = rusqlite::Connection::open(&db_path).expect("Failed to open database");
    let _: i32 = conn.query_row("SELECT 1", [], |row| row.get(0)).expect("Database connection test failed");
    println!("Database connected");

    // Initialize storage
    let storage_conn = rusqlite::Connection::open(&db_path).expect("Failed to open storage database");
    let repo = SqliteRepository::new(storage_conn).expect("Failed to initialize storage");
    let repo: Arc<dyn Repository> = Arc::new(repo);
    println!("Storage initialized");

    // Load schema
    let schema_path = env::var("SCHEMA_PATH").unwrap_or_else(|_| "./contenttypes.yaml".to_string());
    let schema_yaml = std::fs::read_to_string(&schema_path)
        .unwrap_or_else(|e| panic!("Failed to read schema at {}: {}", schema_path, e));
    let registry = Registry::from_yaml(&schema_yaml)
        .unwrap_or_else(|e| panic!("Failed to parse schema: {}", e));
    let registry = Arc::new(registry);
    println!("Schema loaded");

    // Build GraphQL schema
    let graphql_schema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(registry.clone())
        .data(repo.clone())
        .finish();

    // Build router
    let app = Router::new()
        .route("/health", get(health))
        .route("/graphql", get(graphql_playground).post(graphql_handler))
        .with_state(graphql_schema);

    // Bind and serve
    let addr = format!("{}:{}", host, port);
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .expect("Failed to bind");

    println!("Server listening on {}", addr);

    axum::serve(listener, app)
        .await
        .expect("Server failed");
}

async fn health() -> Json<Value> {
    Json(json!({"status": "ok"}))
}

async fn graphql_handler(
    schema: axum::extract::State<Schema<QueryRoot, MutationRoot, EmptySubscription>>,
    req: async_graphql_axum::GraphQLRequest,
) -> async_graphql_axum::GraphQLResponse {
    schema.execute(req.into_inner()).await.into()
}

async fn graphql_playground() -> impl axum::response::IntoResponse {
    axum::response::Html(async_graphql::http::playground_source(
        async_graphql::http::GraphQLPlaygroundConfig::new("/graphql"),
    ))
}
