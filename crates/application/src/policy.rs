//! Role-based access policy evaluation, record-level ownership conditions,
//! and field-level visibility/editability enforcement (ADR 0078).

use serde_json::{Map, Value};
use std::collections::BTreeMap;
use storage::{AccessScope, Action, FieldAccess, Record, Role, RolePermission};

/// Effective permission policy for a `(role, record_type)` pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypePolicy {
    /// Which records may be created.
    pub create: AccessScope,
    /// Which records may be read.
    pub read: AccessScope,
    /// Which records may be updated.
    pub update: AccessScope,
    /// Which records may be deleted.
    pub delete: AccessScope,
    /// Which records may be published.
    pub publish: AccessScope,
    /// Which records may be approved.
    pub approve: AccessScope,
    /// Which records may be submitted for review.
    pub request_review: AccessScope,
    /// Per-field access overrides.
    pub field_rules: BTreeMap<String, FieldAccess>,
}

impl TypePolicy {
    /// Unrestricted access granted to administrators.
    #[must_use]
    pub fn full_access() -> Self {
        Self {
            create: AccessScope::All,
            read: AccessScope::All,
            update: AccessScope::All,
            delete: AccessScope::All,
            publish: AccessScope::All,
            approve: AccessScope::All,
            request_review: AccessScope::All,
            field_rules: BTreeMap::new(),
        }
    }

    /// Deny-by-default policy for custom roles without an explicit grant.
    #[must_use]
    pub fn deny_all() -> Self {
        Self {
            create: AccessScope::None,
            read: AccessScope::None,
            update: AccessScope::None,
            delete: AccessScope::None,
            publish: AccessScope::None,
            approve: AccessScope::None,
            request_review: AccessScope::None,
            field_rules: BTreeMap::new(),
        }
    }

    /// Converts a stored role permission into a policy.
    #[must_use]
    pub fn from_permission(permission: RolePermission) -> Self {
        Self {
            create: permission.create_scope,
            read: permission.read_scope,
            update: permission.update_scope,
            delete: permission.delete_scope,
            publish: permission.publish_scope,
            approve: permission.approve_scope,
            request_review: permission.request_review_scope,
            field_rules: permission.field_rules,
        }
    }

    /// Fallback policy from `contenttypes.yaml` per-type `permissions` and ADR 0017 role defaults.
    #[must_use]
    pub fn from_fallback(
        role: &Role,
        yaml_permissions: Option<&schema::CollectionPermissions>,
    ) -> Self {
        if role.is_admin() {
            return Self::full_access();
        }
        let scope = |action: Action, key: &str| {
            let allowed = yaml_permissions
                .and_then(|perms| perms.allows(key, role.as_str()))
                .unwrap_or_else(|| role.can(action));
            if allowed {
                AccessScope::All
            } else {
                AccessScope::None
            }
        };
        Self {
            create: scope(Action::Create, "create"),
            read: scope(Action::Read, "read"),
            update: scope(Action::Update, "update"),
            delete: scope(Action::Delete, "delete"),
            publish: scope(Action::Publish, "publish"),
            approve: scope(Action::Approve, "approve"),
            request_review: scope(Action::RequestReview, "request_review"),
            field_rules: BTreeMap::new(),
        }
    }

    /// The rights that both policies grant: the narrower scope for each action and the
    /// stricter rule for each field (ADR 0106).
    #[must_use]
    pub fn narrowed_by(mut self, limit: Self) -> Self {
        self.create = self.create.min(limit.create);
        self.read = self.read.min(limit.read);
        self.update = self.update.min(limit.update);
        self.delete = self.delete.min(limit.delete);
        self.publish = self.publish.min(limit.publish);
        self.approve = self.approve.min(limit.approve);
        self.request_review = self.request_review.min(limit.request_review);
        for (field, access) in limit.field_rules {
            let stricter = self.field_access(&field).max(access);
            self.field_rules.insert(field, stricter);
        }
        self
    }

    /// Record scope granted for `action`.
    #[must_use]
    pub fn scope_for(&self, action: Action) -> AccessScope {
        match action {
            Action::Create => self.create,
            Action::Read => self.read,
            Action::Update => self.update,
            Action::Delete => self.delete,
            Action::Publish => self.publish,
            Action::Approve => self.approve,
            Action::RequestReview => self.request_review,
        }
    }

    /// Returns whether `actor_id` may perform `action` on a record owned by `record_owner`.
    #[must_use]
    pub fn allows_record(
        &self,
        action: Action,
        actor_id: Option<&str>,
        record_owner: Option<&str>,
    ) -> bool {
        match self.scope_for(action) {
            AccessScope::All => true,
            AccessScope::None => false,
            AccessScope::Own => match action {
                Action::Create => true,
                _ => matches!((actor_id, record_owner), (Some(a), Some(o)) if a == o),
            },
        }
    }

    /// Access level for `field`; editable unless a rule says otherwise.
    #[must_use]
    pub fn field_access(&self, field: &str) -> FieldAccess {
        self.field_rules
            .get(field)
            .copied()
            .unwrap_or(FieldAccess::Editable)
    }

    /// Returns whether any field is restricted.
    #[must_use]
    pub fn has_field_restrictions(&self) -> bool {
        self.field_rules
            .values()
            .any(|access| !matches!(access, FieldAccess::Editable))
    }

    /// Strips any `Hidden` top-level fields from a record data JSON object.
    #[must_use]
    pub fn filter_read_data(&self, data: &Value) -> Value {
        if !self.has_field_restrictions() {
            return data.clone();
        }
        let Some(object) = data.as_object() else {
            return data.clone();
        };
        let mut filtered = Map::with_capacity(object.len());
        for (key, value) in object {
            if self.field_access(key).is_readable() {
                filtered.insert(key.clone(), value.clone());
            }
        }
        Value::Object(filtered)
    }

    /// Strips any `Hidden` top-level fields from a `Record`.
    #[must_use]
    pub fn filter_read_record(&self, mut record: Record) -> Record {
        if self.has_field_restrictions() {
            record.data = self.filter_read_data(&record.data);
        }
        record
    }

    /// Checks whether an API write (`REST`, `GraphQL`, `MCP`) attempts to set or modify
    /// any field marked `ReadOnly` or `Hidden`. Returns the list of offending field names.
    ///
    /// # Errors
    ///
    /// Returns the names of fields the policy does not allow the caller to write.
    pub fn check_write_data(
        &self,
        incoming: &Value,
        existing: Option<&Value>,
    ) -> Result<(), Vec<String>> {
        if !self.has_field_restrictions() {
            return Ok(());
        }
        let Some(incoming_obj) = incoming.as_object() else {
            return Ok(());
        };
        let existing_obj = existing.and_then(Value::as_object);
        let mut forbidden = Vec::new();
        for (key, access) in &self.field_rules {
            if access.is_writable() {
                continue;
            }
            let Some(new_val) = incoming_obj.get(key) else {
                continue;
            };
            let unchanged = existing_obj
                .and_then(|obj| obj.get(key))
                .is_some_and(|old_val| old_val == new_val);
            if !unchanged {
                forbidden.push(key.clone());
            }
        }
        if forbidden.is_empty() {
            Ok(())
        } else {
            Err(forbidden)
        }
    }

    /// Whether the role may set `field` through a write.
    #[must_use]
    pub fn is_field_writable(&self, field: &str) -> bool {
        self.field_rules
            .get(field)
            .is_none_or(|access| access.is_writable())
    }

    /// Drops the `ReadOnly` and `Hidden` fields from `data`, for data copied from another record.
    #[must_use]
    pub fn without_unwritable_fields(&self, data: &Value) -> Value {
        let Some(obj) = data.as_object() else {
            return data.clone();
        };
        let mut kept = obj.clone();
        for (key, access) in &self.field_rules {
            if !access.is_writable() {
                kept.remove(key);
            }
        }
        Value::Object(kept)
    }

    /// Merges `ReadOnly` and `Hidden` field values from `existing` into `incoming` so that
    /// server-rendered admin forms never accidentally overwrite or blank restricted fields.
    pub fn preserve_unwritable_fields(&self, incoming: &Value, existing: Option<&Value>) -> Value {
        if !self.has_field_restrictions() {
            return incoming.clone();
        }
        let Some(incoming_obj) = incoming.as_object() else {
            return incoming.clone();
        };
        let existing_obj = existing.and_then(Value::as_object);
        let mut merged = incoming_obj.clone();
        for (key, access) in &self.field_rules {
            if access.is_writable() {
                continue;
            }
            match existing_obj.and_then(|obj| obj.get(key)) {
                Some(old_val) => {
                    merged.insert(key.clone(), old_val.clone());
                }
                None => {
                    merged.remove(key);
                }
            }
        }
        Value::Object(merged)
    }
}

/// Applies a partial update: keys the client sends replace the stored values,
/// keys it omits keep them. An explicit `null` clears the value. Editor forms
/// send every field and keep replace semantics; API writes use this merge.
#[must_use]
pub fn merge_record_data(existing: &Value, incoming: &Value) -> Value {
    match (existing, incoming) {
        (Value::Object(current), Value::Object(changes)) => {
            let mut merged = current.clone();
            for (key, value) in changes {
                merged.insert(key.clone(), value.clone());
            }
            Value::Object(merged)
        }
        _ => incoming.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_limit_narrows_every_right_and_adds_none() {
        let mut owner = TypePolicy::full_access();
        owner.delete = AccessScope::None;
        owner.update = AccessScope::Own;
        owner.field_rules = BTreeMap::from([
            ("price".to_string(), FieldAccess::Hidden),
            ("slug".to_string(), FieldAccess::ReadOnly),
        ]);
        let mut limit = TypePolicy::full_access();
        limit.publish = AccessScope::None;
        limit.read = AccessScope::Own;
        limit.field_rules = BTreeMap::from([
            ("price".to_string(), FieldAccess::Editable),
            ("notes".to_string(), FieldAccess::Hidden),
        ]);
        for both in [
            owner.clone().narrowed_by(limit.clone()),
            limit.narrowed_by(owner),
        ] {
            assert_eq!(both.create, AccessScope::All);
            assert_eq!(both.read, AccessScope::Own);
            assert_eq!(both.update, AccessScope::Own);
            assert_eq!(both.delete, AccessScope::None);
            assert_eq!(both.publish, AccessScope::None);
            assert_eq!(both.field_access("price"), FieldAccess::Hidden);
            assert_eq!(both.field_access("slug"), FieldAccess::ReadOnly);
            assert_eq!(both.field_access("notes"), FieldAccess::Hidden);
        }
    }

    #[test]
    fn enforces_own_scope_and_field_visibility_rules() {
        let mut field_rules = BTreeMap::new();
        field_rules.insert("internal_notes".to_string(), FieldAccess::Hidden);
        field_rules.insert("slug".to_string(), FieldAccess::ReadOnly);

        let policy = TypePolicy::from_permission(RolePermission {
            role_slug: "copywriter".to_string(),
            record_type: "articles".to_string(),
            create_scope: AccessScope::Own,
            read_scope: AccessScope::Own,
            update_scope: AccessScope::Own,
            delete_scope: AccessScope::None,
            publish_scope: AccessScope::None,
            approve_scope: AccessScope::None,
            request_review_scope: AccessScope::None,
            field_rules,
        });

        assert!(policy.allows_record(Action::Create, Some("u1"), None));
        assert!(policy.allows_record(Action::Read, Some("u1"), Some("u1")));
        assert!(!policy.allows_record(Action::Read, Some("u1"), Some("u2")));
        assert!(!policy.allows_record(Action::Delete, Some("u1"), Some("u1")));

        let stored = json!({
            "title": "Hello",
            "slug": "hello",
            "internal_notes": "Secret"
        });
        let filtered = policy.filter_read_data(&stored);
        assert_eq!(filtered.get("title"), Some(&json!("Hello")));
        assert_eq!(filtered.get("slug"), Some(&json!("hello")));
        assert!(filtered.get("internal_notes").is_none());

        let unchanged_write = json!({"title": "Updated", "slug": "hello"});
        assert!(policy
            .check_write_data(&unchanged_write, Some(&stored))
            .is_ok());

        let illegal_write = json!({"title": "Updated", "slug": "hacked"});
        assert_eq!(
            policy.check_write_data(&illegal_write, Some(&stored)),
            Err(vec!["slug".to_string()])
        );

        let preserved = policy.preserve_unwritable_fields(&illegal_write, Some(&stored));
        assert_eq!(preserved.get("slug"), Some(&json!("hello")));
        assert_eq!(preserved.get("internal_notes"), Some(&json!("Secret")));
        assert_eq!(preserved.get("title"), Some(&json!("Updated")));
    }
}
