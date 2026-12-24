//! `SearchRepository` implementation for `PostgresRepository`.

use super::PostgresRepository;
use crate::StorageResult;
use async_trait::async_trait;
use std::fmt::Write as _;

#[async_trait]
impl crate::SearchRepository for PostgresRepository {
    async fn upsert_search_document(
        &self,
        id: &str,
        record_type: &str,
        scope: crate::SearchScope,
        locale: &str,
        title: &str,
        body: &str,
    ) -> StorageResult<()> {
        let scope = scope.as_str();
        let title_folded = crate::fold_search_text(title);
        let body_folded = crate::fold_search_text(body);
        let client = self.pool.get().await?;
        client
            .execute(
                "INSERT INTO records_search (record_id, scope, locale, record_type, title, body, search_vector)
                 VALUES ($1, $2, $3, $4, $5, $6, setweight(to_tsvector('simple', $7), 'A') || setweight(to_tsvector('simple', $8), 'B'))
                 ON CONFLICT (record_id, scope, locale) DO UPDATE SET
                    record_type = EXCLUDED.record_type,
                    title = EXCLUDED.title,
                    body = EXCLUDED.body,
                    search_vector = EXCLUDED.search_vector",
                &[
                    &id,
                    &scope,
                    &locale,
                    &record_type,
                    &title,
                    &body,
                    &title_folded,
                    &body_folded,
                ],
            )
            .await?;
        Ok(())
    }

    async fn delete_search_document(
        &self,
        id: &str,
        scope: Option<crate::SearchScope>,
        locale: Option<&str>,
    ) -> StorageResult<()> {
        let client = self.pool.get().await?;
        match (scope, locale) {
            (Some(scope), Some(locale)) => {
                let scope = scope.as_str();
                client
                    .execute(
                        "DELETE FROM records_search WHERE record_id = $1 AND scope = $2 AND locale = $3",
                        &[&id, &scope, &locale],
                    )
                    .await?;
            }
            (Some(scope), None) => {
                let scope = scope.as_str();
                client
                    .execute(
                        "DELETE FROM records_search WHERE record_id = $1 AND scope = $2",
                        &[&id, &scope],
                    )
                    .await?;
            }
            (None, Some(locale)) => {
                client
                    .execute(
                        "DELETE FROM records_search WHERE record_id = $1 AND locale = $2",
                        &[&id, &locale],
                    )
                    .await?;
            }
            (None, None) => {
                client
                    .execute("DELETE FROM records_search WHERE record_id = $1", &[&id])
                    .await?;
            }
        }
        Ok(())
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
        let Some(ts_expr) = crate::postgres_tsquery(query, prefix) else {
            return Ok(Vec::new());
        };
        let scope = scope.as_str();
        let limit = i64::try_from(limit.clamp(1, crate::MAX_SEARCH_FETCH)).unwrap_or(20);
        let client = self.pool.get().await?;
        let mut sql = String::from(
            "SELECT record_id, record_type, locale,
                    ts_rank(search_vector, to_tsquery('simple', $1))::double precision AS rank,
                    ts_headline('simple', body, to_tsquery('simple', $1), 'StartSel=, StopSel=, MaxWords=20, MinWords=6') AS snippet
             FROM records_search
             WHERE search_vector @@ to_tsquery('simple', $1)
               AND scope = $2",
        );
        let mut params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = vec![&ts_expr, &scope];
        if let Some(ref rt) = record_type {
            params.push(rt);
            let _ = write!(sql, " AND record_type = ${}", params.len());
        }
        if let Some(ref loc) = locale {
            params.push(loc);
            let _ = write!(sql, " AND (locale = ${} OR locale = '')", params.len());
        }
        params.push(&limit);
        let _ = write!(
            sql,
            " ORDER BY rank DESC, record_id ASC, locale ASC LIMIT ${}",
            params.len()
        );

        let rows = client.query(&sql, &params).await?;
        let mut hits = Vec::with_capacity(rows.len());
        for row in rows {
            let loc: String = row.get(2);
            let snippet: String = row.get(4);
            hits.push(crate::SearchHit {
                id: row.get(0),
                record_type: row.get(1),
                locale: (!loc.is_empty()).then_some(loc),
                rank: row.get(3),
                snippet: (!snippet.trim().is_empty()).then_some(snippet),
            });
        }
        Ok(hits)
    }

    async fn list_search_index_entries(&self) -> StorageResult<Vec<crate::StoredSearchEntry>> {
        let client = self.pool.get().await?;
        let rows = client
            .query(
                "SELECT record_id, record_type, scope, locale, title, body
                 FROM records_search
                 ORDER BY record_id, scope, locale",
                &[],
            )
            .await?;
        let mut entries = Vec::with_capacity(rows.len());
        for row in rows {
            let scope_str: String = row.get(2);
            let scope = crate::SearchScope::parse(&scope_str)
                .ok_or_else(|| format!("unknown search index scope '{scope_str}'"))?;
            entries.push(crate::StoredSearchEntry {
                record_id: row.get(0),
                record_type: row.get(1),
                scope,
                locale: row.get(3),
                title: row.get(4),
                body: row.get(5),
            });
        }
        Ok(entries)
    }
}
