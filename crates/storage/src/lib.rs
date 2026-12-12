use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::error::Error;

pub mod postgres;
pub mod sqlite;

#[derive(Debug, Clone)]
pub struct SortOptions {
    pub field: String,
    pub ascending: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    #[serde(rename = "type")]
    pub record_type: String,
    pub data: Value,
    pub created_at: String,
    pub updated_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRecord {
    #[serde(rename = "type")]
    pub record_type: String,
    pub data: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateRecord {
    pub data: Value,
}

#[async_trait]
pub trait Repository: Send + Sync {
    async fn create(&self, record: &CreateRecord) -> Result<Record, Box<dyn Error + Send + Sync>>;
    async fn read(&self, id: &str) -> Result<Option<Record>, Box<dyn Error + Send + Sync>>;
    async fn update(
        &self,
        id: &str,
        record: &UpdateRecord,
    ) -> Result<Record, Box<dyn Error + Send + Sync>>;
    async fn delete(&self, id: &str) -> Result<bool, Box<dyn Error + Send + Sync>>;
    async fn publish(&self, id: &str) -> Result<bool, Box<dyn Error + Send + Sync>>;
    async fn unpublish(&self, id: &str) -> Result<bool, Box<dyn Error + Send + Sync>>;
    async fn read_published(
        &self,
        id: &str,
    ) -> Result<Option<Record>, Box<dyn Error + Send + Sync>>;
    async fn list_published(
        &self,
        record_type: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Record>, Box<dyn Error + Send + Sync>>;
    async fn list(
        &self,
        record_type: &str,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Record>, Box<dyn Error + Send + Sync>>;
    async fn list_filtered(
        &self,
        record_type: &str,
        filter: Option<&Value>,
        sort: Option<&SortOptions>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<Record>, Box<dyn Error + Send + Sync>>;
    async fn get_metadata(&self, key: &str)
        -> Result<Option<String>, Box<dyn Error + Send + Sync>>;
    async fn set_metadata(
        &self,
        key: &str,
        value: &str,
    ) -> Result<(), Box<dyn Error + Send + Sync>>;
}

pub async fn create_repository(
    database_url: &str,
) -> Result<Box<dyn Repository>, Box<dyn Error + Send + Sync>> {
    if database_url.starts_with("postgres://") || database_url.starts_with("postgresql://") {
        let repo = postgres::PostgresRepository::connect(database_url).await?;
        Ok(Box::new(repo))
    } else {
        // Default to SQLite
        let repo = sqlite::SqliteRepository::connect(database_url).await?;
        Ok(Box::new(repo))
    }
}
