//! `SearchRepository` implementation for `SqliteRepository`.

use super::{params, Arc, Error, SqliteRepository};
use crate::StorageResult;
use async_trait::async_trait;
use std::fmt::Write as _;

#[async_trait]
impl crate::SearchRepository for SqliteRepository {
    async fn upsert_search_document(
        &self,
        id: &str,
        record_type: &str,
        scope: crate::SearchScope,
        locale: &str,
        title: &str,
        body: &str,
    ) -> StorageResult<()> {
        let id = id.to_string();
        let record_type = record_type.to_string();
        let scope = scope.as_str().to_string();
        let locale = locale.to_string();
        let title = title.to_string();
        let body = body.to_string();
        let title_folded = crate::fold_search_text(&title);
        let body_folded = crate::fold_search_text(&body);
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let tx = conn.transaction()?;
            tx.execute(
                "DELETE FROM records_fts WHERE record_id = ?1 AND scope = ?2 AND locale = ?3",
                params![&id, &scope, &locale],
            )?;
            tx.execute(
                "INSERT INTO records_fts (record_id, record_type, scope, locale, title, body, title_folded, body_folded)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    &id,
                    &record_type,
                    &scope,
                    &locale,
                    &title,
                    &body,
                    &title_folded,
                    &body_folded
                ],
            )?;
            tx.commit()?;
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await?
        .map_err(Into::into)
    }

    async fn delete_search_document(
        &self,
        id: &str,
        scope: Option<crate::SearchScope>,
        locale: Option<&str>,
    ) -> StorageResult<()> {
        let id = id.to_string();
        let scope = scope.map(|s| s.as_str().to_string());
        let locale = locale.map(str::to_string);
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            match (scope, locale) {
                (Some(scope), Some(locale)) => {
                    conn.execute(
                        "DELETE FROM records_fts WHERE record_id = ?1 AND scope = ?2 AND locale = ?3",
                        params![&id, &scope, &locale],
                    )?;
                }
                (Some(scope), None) => {
                    conn.execute(
                        "DELETE FROM records_fts WHERE record_id = ?1 AND scope = ?2",
                        params![&id, &scope],
                    )?;
                }
                (None, Some(locale)) => {
                    conn.execute(
                        "DELETE FROM records_fts WHERE record_id = ?1 AND locale = ?2",
                        params![&id, &locale],
                    )?;
                }
                (None, None) => {
                    conn.execute("DELETE FROM records_fts WHERE record_id = ?1", params![&id])?;
                }
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(())
        })
        .await
        ?.map_err(Into::into)
    }

    async fn search_documents(
        &self,
        query: &str,
        record_type: Option<&str>,
        locale: Option<&str>,
        scope: crate::SearchScope,
        prefix: bool,
        limit: usize,
    ) -> StorageResult<Vec<crate::SearchHit>> {
        let Some(match_expr) = crate::fts5_match_query(query, prefix) else {
            return Ok(Vec::new());
        };
        let record_type = record_type.map(str::to_string);
        let locale = locale.map(str::to_string);
        let scope = scope.as_str().to_string();
        let limit = i64::try_from(limit.clamp(1, crate::MAX_SEARCH_FETCH)).unwrap_or(20);
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            // BM25 returns negative values (more negative = better match); negate so higher = better.
            let mut sql = String::from(
                "SELECT record_id, record_type, locale,
                        -bm25(records_fts, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 4.0, 1.0) AS rank,
                        snippet(records_fts, 7, '', '', '…', 18) AS snippet
                 FROM records_fts
                 WHERE records_fts MATCH ?1 AND scope = ?2",
            );
            let mut bound: Vec<rusqlite::types::Value> = vec![
                rusqlite::types::Value::Text(match_expr),
                rusqlite::types::Value::Text(scope),
            ];
            if let Some(rt) = record_type {
                bound.push(rusqlite::types::Value::Text(rt));
                let _ = write!(sql, " AND record_type = ?{}", bound.len());
            }
            if let Some(loc) = locale {
                bound.push(rusqlite::types::Value::Text(loc));
                let _ = write!(sql, " AND (locale = ?{} OR locale = '')", bound.len());
            }
            bound.push(rusqlite::types::Value::Integer(limit));
            let _ = write!(
                sql,
                " ORDER BY rank DESC, record_id ASC, locale ASC LIMIT ?{}",
                bound.len()
            );

            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query(rusqlite::params_from_iter(bound))?;
            let mut hits = Vec::new();
            while let Some(row) = rows.next()? {
                let loc: String = row.get(2)?;
                let snippet: String = row.get(4)?;
                hits.push(crate::SearchHit {
                    id: row.get(0)?,
                    record_type: row.get(1)?,
                    locale: (!loc.is_empty()).then_some(loc),
                    rank: row.get(3)?,
                    snippet: (!snippet.trim().is_empty()).then_some(snippet),
                });
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(hits)
        })
        .await?
        .map_err(Into::into)
    }

    async fn list_search_index_entries(&self) -> StorageResult<Vec<crate::StoredSearchEntry>> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let conn = conn
                .lock()
                .map_err(|error| format!("SQLite lock poisoned: {error}"))?;
            let mut stmt = conn.prepare(
                "SELECT record_id, record_type, scope, locale, title, body
                 FROM records_fts
                 ORDER BY record_id, scope, locale",
            )?;
            let raw_rows: Vec<(String, String, String, String, String, String)> = stmt
                .query_map([], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut entries = Vec::with_capacity(raw_rows.len());
            for (record_id, record_type, scope_str, locale, title, body) in raw_rows {
                let scope = crate::SearchScope::parse(&scope_str)
                    .ok_or_else(|| format!("unknown search index scope '{scope_str}'"))?;
                entries.push(crate::StoredSearchEntry {
                    record_id,
                    record_type,
                    scope,
                    locale,
                    title,
                    body,
                });
            }
            Ok::<_, Box<dyn Error + Send + Sync>>(entries)
        })
        .await?
        .map_err(Into::into)
    }
}
