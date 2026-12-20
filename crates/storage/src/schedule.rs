use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Schedule {
    pub version: i64,
    pub publish_at: Option<i64>,
    pub unpublish_at: Option<i64>,
    pub revision: Option<i64>,
    pub error: Option<String>,
}

impl Schedule {
    pub fn is_active(&self) -> bool {
        self.publish_at.is_some() || self.unpublish_at.is_some()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ScheduleChange {
    pub version: i64,
    pub revision: i64,
    pub publish_at: Option<i64>,
    pub unpublish_at: Option<i64>,
}

pub struct DuePublication {
    pub id: String,
    pub version: i64,
    pub record_type: String,
    pub data: Option<Value>,
    pub expires: bool,
    /// The revision the schedule will publish, for the approval check.
    pub revision: Option<i64>,
}

pub(crate) const COLUMNS: [(&str, &str); 5] = [
    ("publish_at", "BIGINT"),
    ("unpublish_at", "BIGINT"),
    ("scheduled_revision", "INTEGER"),
    ("schedule_version", "BIGINT NOT NULL DEFAULT 0"),
    ("schedule_error", "TEXT"),
];

pub(crate) const INDEXES: &str =
    "CREATE INDEX IF NOT EXISTS idx_records_publish_at ON records(publish_at)
       WHERE publish_at IS NOT NULL AND schedule_error IS NULL;
     CREATE INDEX IF NOT EXISTS idx_records_unpublish_at ON records(unpublish_at)
       WHERE unpublish_at IS NOT NULL AND schedule_error IS NULL;";

pub(crate) const CHANGE: &str =
    "UPDATE records SET publish_at = ?4, unpublish_at = ?5,
       scheduled_revision = CASE WHEN CAST(?4 AS BIGINT) IS NULL THEN NULL ELSE revision END,
       schedule_version = schedule_version + 1, schedule_error = NULL
     WHERE id = ?1 AND revision = CAST(?2 AS BIGINT) AND schedule_version = ?3
       AND (CAST(?4 AS BIGINT) IS NOT NULL OR CAST(?5 AS BIGINT) IS NULL OR published_revision IS NOT NULL)";

pub(crate) const DUE: &str = "SELECT r.id, r.schedule_version, r.type, v.data,
       CASE WHEN r.unpublish_at <= ?1 THEN TRUE ELSE FALSE END, r.scheduled_revision
     FROM records r LEFT JOIN record_revisions v
       ON v.record_id = r.id AND v.revision = r.scheduled_revision
     WHERE r.deleted_at IS NULL AND r.schedule_error IS NULL AND (r.publish_at <= ?1 OR r.unpublish_at <= ?1)
     ORDER BY CASE WHEN r.publish_at IS NULL THEN r.unpublish_at
                   WHEN r.unpublish_at IS NULL OR r.publish_at < r.unpublish_at THEN r.publish_at
                   ELSE r.unpublish_at END, r.id
     LIMIT ?2";

pub(crate) const PUBLISH: &str = "UPDATE records SET published_revision = scheduled_revision,
       first_published_at = COALESCE(first_published_at, ?3), last_published_at = ?3,
       publish_at = NULL, scheduled_revision = NULL, schedule_version = schedule_version + 1
     WHERE id = ?1 AND schedule_version = ?2 AND scheduled_revision IS NOT NULL";

pub(crate) const EXPIRE: &str =
    "UPDATE records SET published_revision = NULL, publish_at = NULL, unpublish_at = NULL,
       scheduled_revision = NULL, schedule_version = schedule_version + 1, schedule_error = NULL
     WHERE id = ?1 AND schedule_version = ?2";

pub(crate) const FAIL: &str =
    "UPDATE records SET schedule_error = ?3, schedule_version = schedule_version + 1
     WHERE id = ?1 AND schedule_version = ?2";

/// Discarding the draft drops a scheduled publish of the discarded revision. A scheduled unpublish
/// of the live revision stays, since discarding does not change what is live.
pub(crate) const DROP_PUBLISH: &str = "publish_at = NULL, scheduled_revision = NULL,
     schedule_version = schedule_version + 1, schedule_error = NULL";

pub(crate) const CLEAR: &str = "publish_at = NULL, unpublish_at = NULL, scheduled_revision = NULL,
     schedule_version = schedule_version + 1, schedule_error = NULL";
