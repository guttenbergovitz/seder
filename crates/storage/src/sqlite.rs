use crate::{CreateRecord, Record, Repository, SortOptions, UpdateRecord};
use async_trait::async_trait;
use rusqlite::{Connection, params};
use serde_json::Value;
use std::error::Error;
use std::sync::{Arc, Mutex};

pub struct SqliteRepository {
    conn: Arc<Mutex<Connection>>,
}

impl SqliteRepository {
    pub async fn connect(path: &str) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let path = path.to_string();
        tokio::task::spawn_blocking(move || {
            let conn = Connection::open(&path)?;
            conn.execute(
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
                [],
            )?;

            // ponytail: ALTER TABLE for existing DBs - fails silently if columns exist
            let _ = conn.execute("ALTER TABLE records ADD COLUMN locale TEXT", []);
            let _ = conn.execute("ALTER TABLE records ADD COLUMN base_id TEXT", []);

            conn.execute(
                "CREATE INDEX IF NOT EXISTS idx_records_type ON records(type)",
                [],
            )?;

            conn.execute(
                r#"
                CREATE TABLE IF NOT EXISTS schema_metadata (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                )
                "#,
                [],
            )?;

            Ok::<_, Box<dyn Error + Send + Sync>>(Self {
                conn: Arc::new(Mutex::new(conn)),
            })
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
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
impl Repository for SqliteRepository {
    async fn create(&self, record: &CreateRecord) -> Result<Record, Box<dyn Error + Send + Sync>> {
        let id = Self::generate_id();
        let now = Self::now();
        let data_json = serde_json::to_string(&record.data)?;
        let record_type = record.record_type.clone();
        let data = record.data.clone();

        let conn = self.conn.clone();
        let id_clone = id.clone();
        let record_type_clone = record_type.clone();
        let data_json_clone = data_json.clone();
        let now_clone = now.clone();

        let locale_clone = record.locale.clone();
        let base_id_clone = record.base_id.clone();

        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap();
            conn.execute(
                "INSERT INTO records (id, type, data, created_at, updated_at, locale, base_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![&id_clone, &record_type_clone, &data_json_clone, &now_clone, &now_clone, &locale_clone, &base_id_clone],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)??;

        Ok(Record {
            id,
            record_type,
            data,
            created_at: now.clone(),
            updated_at: now,
            locale: record.locale.clone(),
            base_id: record.base_id.clone(),
        })
    }

    async fn read(&self, id: &str) -> Result<Option<Record>, Box<dyn Error + Send + Sync>> {
        let id = id.to_string();
        let conn = self.conn.clone();

        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap();
            let mut stmt = conn.prepare(
                "SELECT id, type, data, created_at, updated_at, locale, base_id FROM records WHERE id = ?1"
            )?;

            let mut rows = stmt.query(params![&id])?;

            if let Some(row) = rows.next()? {
                let data_json: String = row.get(2)?;
                Ok(Some(Record {
                    id: row.get(0)?,
                    record_type: row.get(1)?,
                    data: serde_json::from_str(&data_json)?,
                    created_at: row.get(3)?,
                    updated_at: row.get(4)?,
                    locale: row.get(5)?,
                    base_id: row.get(6)?,
                }))
            } else {
                Ok(None)
            }
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn update(&self, id: &str, record: &UpdateRecord) -> Result<Record, Box<dyn Error + Send + Sync>> {
        let now = Self::now();
        let data_json = serde_json::to_string(&record.data)?;
        let id = id.to_string();
        let data = record.data.clone();

        let conn = self.conn.clone();
        let id_clone = id.clone();
        let data_json_clone = data_json.clone();
        let now_clone = now.clone();

        let record_type = tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap();
            let record_type: String = conn.query_row(
                "SELECT type FROM records WHERE id = ?1",
                params![&id_clone],
                |row| row.get(0),
            )?;

            conn.execute(
                "UPDATE records SET data = ?1, updated_at = ?2 WHERE id = ?3",
                params![&data_json_clone, &now_clone, &id_clone],
            )?;

            Ok::<_, Box<dyn Error + Send + Sync>>(record_type)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)??;

        Ok(Record {
            id,
            record_type,
            data,
            created_at: String::new(),
            updated_at: now,
            locale: None,
            base_id: None,
        })
    }

    async fn delete(&self, id: &str) -> Result<bool, Box<dyn Error + Send + Sync>> {
        let id = id.to_string();
        let conn = self.conn.clone();

        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap();
            let affected = conn.execute("DELETE FROM records WHERE id = ?1", params![&id])?;
            Ok::<_, Box<dyn Error + Send + Sync>>(affected > 0)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn list(&self, record_type: &str, limit: usize, offset: usize) -> Result<Vec<Record>, Box<dyn Error + Send + Sync>> {
        let record_type = record_type.to_string();
        let conn = self.conn.clone();

        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap();
            let mut stmt = conn.prepare(
                "SELECT id, type, data, created_at, updated_at, locale, base_id FROM records WHERE type = ?1 LIMIT ?2 OFFSET ?3"
            )?;

            let rows = stmt.query_map(params![&record_type, limit, offset], |row| {
                let data_json: String = row.get(2)?;
                Ok(Record {
                    id: row.get(0)?,
                    record_type: row.get(1)?,
                    data: serde_json::from_str(&data_json).unwrap(),
                    created_at: row.get(3)?,
                    updated_at: row.get(4)?,
                    locale: row.get(5)?,
                    base_id: row.get(6)?,
                })
            })?;

            let mut records = Vec::new();
            for record in rows {
                records.push(record?);
            }

            Ok::<_, Box<dyn Error + Send + Sync>>(records)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn get_metadata(&self, key: &str) -> Result<Option<String>, Box<dyn Error + Send + Sync>> {
        let key = key.to_string();
        let conn = self.conn.clone();

        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap();
            let mut stmt = conn.prepare("SELECT value FROM schema_metadata WHERE key = ?1")?;
            let mut rows = stmt.query(params![&key])?;

            if let Some(row) = rows.next()? {
                Ok(Some(row.get(0)?))
            } else {
                Ok(None)
            }
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn set_metadata(&self, key: &str, value: &str) -> Result<(), Box<dyn Error + Send + Sync>> {
        let key = key.to_string();
        let value = value.to_string();
        let conn = self.conn.clone();

        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO schema_metadata (key, value) VALUES (?1, ?2)",
                params![&key, &value],
            )?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }

    async fn list_filtered(
        &self,
        record_type: &str,
        filter: Option<&Value>,
        sort: Option<&SortOptions>,
        limit: usize,
        offset: usize
    ) -> Result<Vec<Record>, Box<dyn Error + Send + Sync>> {
        let record_type = record_type.to_string();
        let conn = self.conn.clone();

        // Build WHERE clause from filter
        let (where_clause, filter_json) = if let Some(f) = filter {
            let obj = f.as_object().ok_or("Filter must be JSON object")?;
            let conditions: Vec<String> = obj.keys()
                .map(|k| format!("json_extract(data, '$.{}') = json_extract(?1, '$.{}')", k, k))
                .collect();
            if conditions.is_empty() {
                (String::new(), None)
            } else {
                (format!(" AND {}", conditions.join(" AND ")), Some(serde_json::to_string(f)?))
            }
        } else {
            (String::new(), None)
        };

        // Build ORDER BY clause
        let order_clause = if let Some(s) = sort {
            format!(" ORDER BY json_extract(data, '$.{}') {}",
                    s.field,
                    if s.ascending { "ASC" } else { "DESC" })
        } else {
            String::new()
        };

        tokio::task::spawn_blocking(move || {
            let conn = conn.lock().unwrap();

            let mut records = Vec::new();

            if let Some(fj) = filter_json {
                let sql = format!(
                    "SELECT id, type, data, created_at, updated_at, locale, base_id FROM records WHERE type = ?1{}{} LIMIT ?3 OFFSET ?4",
                    where_clause,
                    order_clause
                );
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(params![&record_type, &fj, limit, offset], |row| {
                    let data_json: String = row.get(2)?;
                    Ok(Record {
                        id: row.get(0)?,
                        record_type: row.get(1)?,
                        data: serde_json::from_str(&data_json).unwrap(),
                        created_at: row.get(3)?,
                        updated_at: row.get(4)?,
                        locale: row.get(5)?,
                        base_id: row.get(6)?,
                    })
                })?;
                for record in rows {
                    records.push(record?);
                }
            } else {
                let sql = format!(
                    "SELECT id, type, data, created_at, updated_at, locale, base_id FROM records WHERE type = ?1{} LIMIT ?2 OFFSET ?3",
                    order_clause
                );
                let mut stmt = conn.prepare(&sql)?;
                let rows = stmt.query_map(params![&record_type, limit, offset], |row| {
                    let data_json: String = row.get(2)?;
                    Ok(Record {
                        id: row.get(0)?,
                        record_type: row.get(1)?,
                        data: serde_json::from_str(&data_json).unwrap(),
                        created_at: row.get(3)?,
                        updated_at: row.get(4)?,
                        locale: row.get(5)?,
                        base_id: row.get(6)?,
                    })
                })?;
                for record in rows {
                    records.push(record?);
                }
            }

            Ok::<_, Box<dyn Error + Send + Sync>>(records)
        })
        .await
        .map_err(|e| Box::new(e) as Box<dyn Error + Send + Sync>)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    async fn test_repo() -> SqliteRepository {
        SqliteRepository::connect(":memory:").await.unwrap()
    }

    #[tokio::test]
    async fn test_create_read() {
        let repo = test_repo().await;
        let create = CreateRecord {
            record_type: "articles".to_string(),
            data: json!({"title": "Test"}),
            locale: None,
            base_id: None,
        };

        let record = repo.create(&create).await.unwrap();
        assert_eq!(record.record_type, "articles");
        assert_eq!(record.data["title"], "Test");

        let fetched = repo.read(&record.id).await.unwrap().unwrap();
        assert_eq!(fetched.id, record.id);
        assert_eq!(fetched.data["title"], "Test");
    }

    #[tokio::test]
    async fn test_update() {
        let repo = test_repo().await;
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

        let updated = repo.update(&record.id, &update).await.unwrap();
        assert_eq!(updated.data["title"], "Updated");

        let fetched = repo.read(&record.id).await.unwrap().unwrap();
        assert_eq!(fetched.data["title"], "Updated");
    }

    #[tokio::test]
    async fn test_delete() {
        let repo = test_repo().await;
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
        let repo = test_repo().await;

        for i in 0..5 {
            repo.create(&CreateRecord {
                record_type: "articles".to_string(),
                data: json!({"title": format!("Article {}", i)}),
                locale: None,
                base_id: None,
            }).await.unwrap();
        }

        let records = repo.list("articles", 10, 0).await.unwrap();
        assert_eq!(records.len(), 5);

        let page1 = repo.list("articles", 2, 0).await.unwrap();
        assert_eq!(page1.len(), 2);

        let page2 = repo.list("articles", 2, 2).await.unwrap();
        assert_eq!(page2.len(), 2);
    }

    #[tokio::test]
    async fn test_schema_metadata() {
        let repo = test_repo().await;

        // No metadata initially
        let result = repo.get_metadata("schema_hash").await.unwrap();
        assert!(result.is_none());

        // Set metadata
        repo.set_metadata("schema_hash", "abc123").await.unwrap();

        // Get metadata
        let result = repo.get_metadata("schema_hash").await.unwrap();
        assert_eq!(result, Some("abc123".to_string()));

        // Update metadata
        repo.set_metadata("schema_hash", "def456").await.unwrap();
        let result = repo.get_metadata("schema_hash").await.unwrap();
        assert_eq!(result, Some("def456".to_string()));

        // Different key
        repo.set_metadata("other_key", "value").await.unwrap();
        let result = repo.get_metadata("other_key").await.unwrap();
        assert_eq!(result, Some("value".to_string()));

        // Original key unchanged
        let result = repo.get_metadata("schema_hash").await.unwrap();
        assert_eq!(result, Some("def456".to_string()));
    }
}
