use axum::{routing::get, Json, Router};
use serde_json::{json, Value};
use std::env;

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

    // Build router
    let app = Router::new().route("/health", get(health));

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
