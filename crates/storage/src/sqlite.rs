use crate::{CreateRecord, Record, Repository, UpdateRecord};
use rusqlite::{Connection, params};
use std::error::Error;
use std::sync::{Arc, Mutex};

pub struct SqliteRepository {
    conn: Arc<Mutex<Connection>>,
}

impl SqliteRepository {
    pub fn new(conn: Connection) -> Result<Self, Box<dyn Error>> {
        conn.execute(
            r#"
            CREATE TABLE IF NOT EXISTS records (
                id TEXT PRIMARY KEY,
                type TEXT NOT NULL,
                data TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            )
            "#,
            [],
        )?;

        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_records_type ON records(type)",
            [],
        )?;

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    fn generate_id() -> String {
        // ponytail: use simple counter for now, UUID crate adds 50KB
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        format!("{}", COUNTER.fetch_add(1, Ordering::Relaxed))
    }

    fn now() -> String {
        // ponytail: simple timestamp, chrono adds 100KB
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            .to_string()
    }
}

impl Repository for SqliteRepository {
    fn create(&self, record: &CreateRecord) -> Result<Record, Box<dyn Error>> {
        let id = Self::generate_id();
        let now = Self::now();
        let data_json = serde_json::to_string(&record.data)?;

        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO records (id, type, data, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![&id, &record.record_type, &data_json, &now, &now],
        )?;

        Ok(Record {
            id,
            record_type: record.record_type.clone(),
            data: record.data.clone(),
            created_at: now.clone(),
            updated_at: now,
        })
    }

    fn read(&self, id: &str) -> Result<Option<Record>, Box<dyn Error>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, type, data, created_at, updated_at FROM records WHERE id = ?1"
        )?;

        let mut rows = stmt.query(params![id])?;

        if let Some(row) = rows.next()? {
            let data_json: String = row.get(2)?;
            Ok(Some(Record {
                id: row.get(0)?,
                record_type: row.get(1)?,
                data: serde_json::from_str(&data_json)?,
                created_at: row.get(3)?,
                updated_at: row.get(4)?,
            }))
        } else {
            Ok(None)
        }
    }

    fn update(&self, id: &str, record: &UpdateRecord) -> Result<Record, Box<dyn Error>> {
        let now = Self::now();
        let data_json = serde_json::to_string(&record.data)?;

        let conn = self.conn.lock().unwrap();

        // Get current record type
        let record_type: String = conn.query_row(
            "SELECT type FROM records WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )?;

        conn.execute(
            "UPDATE records SET data = ?1, updated_at = ?2 WHERE id = ?3",
            params![&data_json, &now, id],
        )?;

        Ok(Record {
            id: id.to_string(),
            record_type,
            data: record.data.clone(),
            created_at: String::new(), // not fetched for efficiency
            updated_at: now,
        })
    }

    fn delete(&self, id: &str) -> Result<bool, Box<dyn Error>> {
        let conn = self.conn.lock().unwrap();
        let affected = conn.execute("DELETE FROM records WHERE id = ?1", params![id])?;
        Ok(affected > 0)
    }

    fn list(&self, record_type: &str, limit: usize, offset: usize) -> Result<Vec<Record>, Box<dyn Error>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, type, data, created_at, updated_at FROM records WHERE type = ?1 LIMIT ?2 OFFSET ?3"
        )?;

        let rows = stmt.query_map(params![record_type, limit, offset], |row| {
            let data_json: String = row.get(2)?;
            Ok(Record {
                id: row.get(0)?,
                record_type: row.get(1)?,
                data: serde_json::from_str(&data_json).unwrap(),
                created_at: row.get(3)?,
                updated_at: row.get(4)?,
            })
        })?;

        let mut records = Vec::new();
        for record in rows {
            records.push(record?);
        }

        Ok(records)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn test_repo() -> SqliteRepository {
        let conn = Connection::open_in_memory().unwrap();
        SqliteRepository::new(conn).unwrap()
    }

    #[test]
    fn test_create_read() {
        let repo = test_repo();
        let create = CreateRecord {
            record_type: "articles".to_string(),
            data: json!({"title": "Test"}),
        };

        let record = repo.create(&create).unwrap();
        assert_eq!(record.record_type, "articles");
        assert_eq!(record.data["title"], "Test");

        let fetched = repo.read(&record.id).unwrap().unwrap();
        assert_eq!(fetched.id, record.id);
        assert_eq!(fetched.data["title"], "Test");
    }

    #[test]
    fn test_update() {
        let repo = test_repo();
        let create = CreateRecord {
            record_type: "articles".to_string(),
            data: json!({"title": "Original"}),
        };

        let record = repo.create(&create).unwrap();
        let update = UpdateRecord {
            data: json!({"title": "Updated"}),
        };

        let updated = repo.update(&record.id, &update).unwrap();
        assert_eq!(updated.data["title"], "Updated");

        let fetched = repo.read(&record.id).unwrap().unwrap();
        assert_eq!(fetched.data["title"], "Updated");
    }

    #[test]
    fn test_delete() {
        let repo = test_repo();
        let create = CreateRecord {
            record_type: "articles".to_string(),
            data: json!({"title": "Delete me"}),
        };

        let record = repo.create(&create).unwrap();
        assert!(repo.delete(&record.id).unwrap());
        assert!(repo.read(&record.id).unwrap().is_none());
    }

    #[test]
    fn test_list() {
        let repo = test_repo();

        for i in 0..5 {
            repo.create(&CreateRecord {
                record_type: "articles".to_string(),
                data: json!({"title": format!("Article {}", i)}),
            }).unwrap();
        }

        let records = repo.list("articles", 10, 0).unwrap();
        assert_eq!(records.len(), 5);

        let page1 = repo.list("articles", 2, 0).unwrap();
        assert_eq!(page1.len(), 2);

        let page2 = repo.list("articles", 2, 2).unwrap();
        assert_eq!(page2.len(), 2);
    }
}
