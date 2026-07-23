use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::error::Error;

pub mod sqlite;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    #[serde(rename = "type")]
    pub record_type: String,
    pub data: Value,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRecord {
    #[serde(rename = "type")]
    pub record_type: String,
    pub data: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateRecord {
    pub data: Value,
}

pub trait Repository: Send + Sync {
    fn create(&self, record: &CreateRecord) -> Result<Record, Box<dyn Error>>;
    fn read(&self, id: &str) -> Result<Option<Record>, Box<dyn Error>>;
    fn update(&self, id: &str, record: &UpdateRecord) -> Result<Record, Box<dyn Error>>;
    fn delete(&self, id: &str) -> Result<bool, Box<dyn Error>>;
    fn list(&self, record_type: &str, limit: usize, offset: usize) -> Result<Vec<Record>, Box<dyn Error>>;
}
