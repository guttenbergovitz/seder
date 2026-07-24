use crate::{CreateRecord, Record, Repository, SortOptions, UpdateRecord};
use async_trait::async_trait;
use serde_json::Value;
use std::error::Error;
use std::sync::Arc;
use tokio::sync::Mutex;
use tokio_postgres::{Client, NoTls};

pub struct PostgresRepository {
    conn: Arc<Mutex<Client>>,
}

impl PostgresRepository {
    pub async fn connect(connection_string: &str) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let (client, connection) = tokio_postgres::connect(connection_string, NoTls).await?;

        // Spawn connection task
        tokio::spawn(async move {
            if let Err(e) = connection.await {
                eprintln!("PostgreSQL connection error: {}", e);
            }
        });

        // Create table
        client.execute(
            r#"
            CREATE TABLE IF NOT EXISTS records (
                id TEXT PRIMARY KEY,
                type TEXT NOT NULL,
                data TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                locale TEXT,
                base_id TEXT
            )
            "#,
            &[],
        ).await?;

        // ponytail: ALTER TABLE for existing DBs - safe to run, errors ignored
        let _ = client.execute("ALTER TABLE records ADD COLUMN IF NOT EXISTS locale TEXT", &[]).await;
        let _ = client.execute("ALTER TABLE records ADD COLUMN IF NOT EXISTS base_id TEXT", &[]).await;

        client.execute(
            "CREATE INDEX IF NOT EXISTS idx_records_type ON records(type)",
            &[],
        ).await?;

        client.execute(
            r#"
            CREATE TABLE IF NOT EXISTS schema_metadata (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            )
            "#,
            &[],
        ).await?;

        Ok(Self {
            conn: Arc::new(Mutex::new(client)),
        })
    }

    fn generate_id() -> String {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        format!("{}", COUNTER.fetch_add(1, Ordering::Relaxed))
    }

    fn now() -> String {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            .to_string()
    }
}

#[async_trait]
impl Repository for PostgresRepository {
    async fn create(&self, record: &CreateRecord) -> Result<Record, Box<dyn Error + Send + Sync>> {
        let id = Self::generate_id();
        let now = Self::now();
        let data_json = serde_json::to_string(&record.data)?;

        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO records (id, type, data, created_at, updated_at, locale, base_id) VALUES ($1, $2, $3, $4, $5, $6, $7)",
            &[&id, &record.record_type, &data_json, &now, &now, &record.locale, &record.base_id],
        ).await?;

        Ok(Record {
            id,
            record_type: record.record_type.clone(),
            data: record.data.clone(),
            created_at: now.clone(),
            updated_at: now,
            locale: record.locale.clone(),
            base_id: record.base_id.clone(),
        })
    }

    async fn read(&self, id: &str) -> Result<Option<Record>, Box<dyn Error + Send + Sync>> {
        let conn = self.conn.lock().await;
        let rows = conn.query(
            "SELECT id, type, data, created_at, updated_at, locale, base_id FROM records WHERE id = $1",
            &[&id],
        ).await?;

        if let Some(row) = rows.get(0) {
            let data_json: String = row.get(2);
            Ok(Some(Record {
                id: row.get(0),
                record_type: row.get(1),
                data: serde_json::from_str(&data_json)?,
                created_at: row.get(3),
                updated_at: row.get(4),
                locale: row.get(5),
                base_id: row.get(6),
            }))
        } else {
            Ok(None)
        }
    }

    async fn update(&self, id: &str, record: &UpdateRecord) -> Result<Record, Box<dyn Error + Send + Sync>> {
        let now = Self::now();
        let data_json = serde_json::to_string(&record.data)?;

        let conn = self.conn.lock().await;

        // Get current record type
        let rows = conn.query("SELECT type FROM records WHERE id = $1", &[&id]).await?;
        let record_type: String = rows.get(0).ok_or("Document not found")?.get(0);

        conn.execute(
            "UPDATE records SET data = $1, updated_at = $2 WHERE id = $3",
            &[&data_json, &now, &id],
        ).await?;

        Ok(Record {
            id: id.to_string(),
            record_type,
            data: record.data.clone(),
            created_at: String::new(),
            updated_at: now,
            locale: None,
            base_id: None,
        })
    }

    async fn delete(&self, id: &str) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let conn = self.conn.lock().await;
        let affected = conn.execute("DELETE FROM records WHERE id = $1", &[&id]).await?;
        Ok(affected > 0)
    }

    async fn list(&self, record_type: &str, limit: usize, offset: usize) -> Result<Vec<Record>, Box<dyn Error + Send + Sync>> {
        let conn = self.conn.lock().await;
        let rows = conn.query(
            "SELECT id, type, data, created_at, updated_at, locale, base_id FROM records WHERE type = $1 LIMIT $2 OFFSET $3",
            &[&record_type, &(limit as i64), &(offset as i64)],
        ).await?;

        let mut records = Vec::new();
        for row in rows {
            let data_json: String = row.get(2);
            records.push(Record {
                id: row.get(0),
                record_type: row.get(1),
                data: serde_json::from_str(&data_json)?,
                created_at: row.get(3),
                updated_at: row.get(4),
                locale: row.get(5),
                base_id: row.get(6),
            });
        }

        Ok(records)
    }

    async fn get_metadata(&self, key: &str) -> Result<Option<String>, Box<dyn Error + Send + Sync>> {
        let conn = self.conn.lock().await;
        let rows = conn.query(
            "SELECT value FROM schema_metadata WHERE key = $1",
            &[&key],
        ).await?;

        if let Some(row) = rows.get(0) {
            Ok(Some(row.get(0)))
        } else {
            Ok(None)
        }
    }

    async fn set_metadata(&self, key: &str, value: &str) -> Result<(), Box<dyn Error + Send + Sync>> {
        let conn = self.conn.lock().await;
        conn.execute(
            "INSERT INTO schema_metadata (key, value) VALUES ($1, $2) ON CONFLICT (key) DO UPDATE SET value = $2",
            &[&key, &value],
        ).await?;
        Ok(())
    }

    async fn list_filtered(
        &self,
        record_type: &str,
        filter: Option<&Value>,
        sort: Option<&SortOptions>,
        limit: usize,
        offset: usize
    ) -> Result<Vec<Record>, Box<dyn Error + Send + Sync>> {
        let conn = self.conn.lock().await;

        // Build WHERE clause from filter
        let (where_clause, filter_values): (String, Vec<String>) = if let Some(f) = filter {
            let obj = f.as_object().ok_or("Filter must be JSON object")?;
            let mut conditions = Vec::new();
            let mut values = Vec::new();
            let mut param_num = 2; // $1 is for record_type

            for (key, value) in obj {
                conditions.push(format!("data->>${}::text = ${}::text", param_num, param_num + 1));
                values.push(key.clone());
                values.push(value.as_str().unwrap_or("").to_string());
                param_num += 2;
            }

            if conditions.is_empty() {
                (String::new(), vec![])
            } else {
                (format!(" AND {}", conditions.join(" AND ")), values)
            }
        } else {
            (String::new(), vec![])
        };

        // Build ORDER BY clause
        let order_clause = if let Some(s) = sort {
            format!(" ORDER BY data->>'{}' {}",
                    s.field,
                    if s.ascending { "ASC" } else { "DESC" })
        } else {
            String::new()
        };

        let sql = format!(
            "SELECT id, type, data, created_at, updated_at, locale, base_id FROM records WHERE type = $1{}{} LIMIT ${} OFFSET ${}",
            where_clause,
            order_clause,
            filter_values.len() / 2 + 2,
            filter_values.len() / 2 + 3
        );

        // Build param slice
        let mut params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = vec![&record_type];
        let value_refs: Vec<&str> = filter_values.iter().map(|s| s.as_str()).collect();
        for v in &value_refs {
            params.push(v);
        }
        let limit_i64 = limit as i64;
        let offset_i64 = offset as i64;
        params.push(&limit_i64);
        params.push(&offset_i64);

        let rows = conn.query(&sql, &params).await?;

        let mut records = Vec::new();
        for row in rows {
            let data_json: String = row.get(2);
            records.push(Record {
                id: row.get(0),
                record_type: row.get(1),
                data: serde_json::from_str(&data_json)?,
                created_at: row.get(3),
                updated_at: row.get(4),
                locale: row.get(5),
                base_id: row.get(6),
            });
        }

        Ok(records)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // PostgreSQL tests require running PostgreSQL instance
    // Skip by default, run with: TEST_POSTGRES=1 cargo test

    fn should_test_postgres() -> bool {
        std::env::var("TEST_POSTGRES").is_ok()
    }

    async fn test_repo() -> Option<PostgresRepository> {
        if !should_test_postgres() {
            return None;
        }

        let conn_str = std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "host=localhost user=postgres password=postgres dbname=seder_test".to_string());

        PostgresRepository::connect(&conn_str).await.ok()
    }

    #[tokio::test]
    async fn test_create_read() {
        let Some(repo) = test_repo().await else { return };

        let create = CreateRecord {
            record_type: "articles".to_string(),
            data: json!({"title": "Test"}),
            locale: None,
            base_id: None,
        };

        let record = repo.create(&create).await.unwrap();
        assert_eq!(record.record_type, "articles");

        let fetched = repo.read(&record.id).await.unwrap().unwrap();
        assert_eq!(fetched.data["title"], "Test");
    }

    #[tokio::test]
    async fn test_update() {
        let Some(repo) = test_repo().await else { return };

        let create = CreateRecord {
            record_type: "articles".to_string(),
            data: json!({"title": "Original"}),
            locale: None,
            base_id: None,
        };

        let record = repo.create(&create).await.unwrap();
        let update = UpdateRecord {
            data: json!({"title": "Updated"}),
        };

        repo.update(&record.id, &update).await.unwrap();
        let fetched = repo.read(&record.id).await.unwrap().unwrap();
        assert_eq!(fetched.data["title"], "Updated");
    }

    #[tokio::test]
    async fn test_delete() {
        let Some(repo) = test_repo().await else { return };

        let create = CreateRecord {
            record_type: "articles".to_string(),
            data: json!({"title": "Delete me"}),
            locale: None,
            base_id: None,
        };

        let record = repo.create(&create).await.unwrap();
        assert!(repo.delete(&record.id).await.unwrap());
        assert!(repo.read(&record.id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn test_list() {
        let Some(repo) = test_repo().await else { return };

        for i in 0..3 {
            repo.create(&CreateRecord {
                record_type: "test_articles".to_string(),
                data: json!({"title": format!("Article {}", i)}),
                locale: None,
                base_id: None,
            }).await.unwrap();
        }

        let records = repo.list("test_articles", 10, 0).await.unwrap();
        assert!(records.len() >= 3);
    }

    #[tokio::test]
    async fn test_schema_metadata() {
        let Some(repo) = test_repo().await else { return };

        // Set and get metadata
        repo.set_metadata("schema_hash", "abc123").await.unwrap();
        let result = repo.get_metadata("schema_hash").await.unwrap();
        assert_eq!(result, Some("abc123".to_string()));

        // Update metadata
        repo.set_metadata("schema_hash", "def456").await.unwrap();
        let result = repo.get_metadata("schema_hash").await.unwrap();
        assert_eq!(result, Some("def456".to_string()));
    }
}
