//! `seder source preview|sync` (ADR 0102).

use application::{sources::SourceClient, ContentService};
use schema::{source::lookup, Registry};
use serde_json::Value;
use std::error::Error;

const USAGE: &str =
    "usage: seder source preview <name>\n       seder source sync <name> [--confirm-withdrawals]";
const PREVIEW_ITEMS: usize = 3;
const MAX_SHOWN: usize = 80;

/// Runs `seder source <args>`.
pub async fn run_cli(
    service: &ContentService,
    registry: &Registry,
    args: &[String],
) -> Result<(), Box<dyn Error + Send + Sync>> {
    match args.split_first() {
        Some((command, rest)) if command == "preview" => preview(registry, rest).await,
        Some((command, rest)) if command == "sync" => sync(service, rest).await,
        _ => Err(USAGE.into()),
    }
}

/// Prints the paths available in the first page and how the first items would be mapped.
/// Writes nothing.
async fn preview(registry: &Registry, args: &[String]) -> Result<(), Box<dyn Error + Send + Sync>> {
    let [name] = args else {
        return Err(USAGE.into());
    };
    let source = registry
        .sources
        .get(name)
        .ok_or_else(|| format!("unknown source '{name}'"))?
        .clone();
    let read = source.clone();
    let items = tokio::task::spawn_blocking(move || SourceClient::new(&read)?.first_page())
        .await?
        .map_err(|error| error.to_string())?;
    println!("{} item(s) on the first page.", items.len());
    let Some(first) = items.first() else {
        return Ok(());
    };
    println!("\nPaths in the first item:");
    let mut paths = Vec::new();
    collect_paths(first, "", &mut paths);
    for path in paths {
        let used = source.map.iter().find(|(_, used)| **used == path);
        let used = used.map_or_default(|(field, _)| format!("  -> {field}"));
        let value = lookup(first, &path).map_or_default(shorten);
        println!("  {path} = {value}{used}");
    }
    let fields = registry
        .get_type(&source.record_type)
        .map_or_default(|definition| definition.fields.clone());
    println!("\nMapped to '{}':", source.record_type);
    for item in items.iter().take(PREVIEW_ITEMS) {
        match source.map_item(&fields, item) {
            Ok(mapped) => {
                println!("  id: {}", mapped.id);
                for (field, value) in &mapped.values {
                    println!("    {field}: {}", shorten(value));
                }
            }
            Err(error) => println!("  unusable: {error}"),
        }
    }
    println!("\nNothing was stored.");
    Ok(())
}

/// Runs a source now and reports what changed.
async fn sync(
    service: &ContentService,
    args: &[String],
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let (name, confirm) = match args {
        [name] => (name, false),
        [name, flag] if flag == "--confirm-withdrawals" => (name, true),
        _ => return Err(USAGE.into()),
    };
    let Some(report) = service.sync_source(name, confirm).await? else {
        return Err(format!("source '{name}' is already being synchronised").into());
    };
    println!(
        "{} read, {} created, {} updated, {} withdrawn, {} rejected.",
        report.fetched,
        report.created,
        report.updated,
        report.withdrawn.len(),
        report.rejected
    );
    for item in &report.withdrawn {
        println!("  withdrawn: {} ({})", item.label, item.record_id);
    }
    for reason in &report.rejections {
        println!("  rejected: {reason}");
    }
    if report.deleted_here > 0 {
        println!(
            "{} item(s) were deleted in Seder and stay deleted.",
            report.deleted_here
        );
    }
    if let Some(error) = report.error {
        return Err(error.into());
    }
    if report.held > 0 {
        return Err(format!(
            "{} item(s) disappeared from the source, more than a fifth. Nothing was withdrawn. \
             Check the source, then run again with --confirm-withdrawals.",
            report.held
        )
        .into());
    }
    Ok(())
}

fn collect_paths(value: &Value, prefix: &str, paths: &mut Vec<String>) {
    let join = |key: &str| {
        if prefix.is_empty() {
            key.to_string()
        } else {
            format!("{prefix}.{key}")
        }
    };
    match value {
        Value::Object(object) if !object.is_empty() => {
            for (key, value) in object {
                collect_paths(value, &join(key), paths);
            }
        }
        // The first entry shows the shape of the others.
        Value::Array(values) if !values.is_empty() => collect_paths(&values[0], &join("0"), paths),
        _ => paths.push(prefix.to_string()),
    }
}

fn shorten(value: &Value) -> String {
    let text = value.to_string();
    if text.chars().count() <= MAX_SHOWN {
        return text;
    }
    let start: String = text.chars().take(MAX_SHOWN).collect();
    format!("{start}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_paths_that_lookup_understands() {
        let item =
            serde_json::json!({"sku": 1, "photos": [{"src": "a"}, {"src": "b"}], "tags": []});
        let mut paths = Vec::new();
        collect_paths(&item, "", &mut paths);
        assert_eq!(paths, ["sku", "photos.0.src", "tags"]);
        assert!(paths.iter().all(|path| lookup(&item, path).is_some()));
    }
}
