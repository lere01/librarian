//! Facet verbs: the subject index. `facets` lists assignments or the
//! authority; `facet-import` bulk-loads validated assignments from JSONL
//! ({"path": "...", "facets": {"key": "value", ...}} per line).

use crate::catalog::{now_utc, Library};
use crate::filters::Filters;
use crate::out::{emit, Format};
use crate::policy::Policy;
use anyhow::{bail, Context, Result};
use rusqlite::params_from_iter;
use std::path::Path;

pub fn facets(root: &Path, keys: bool, filter_tokens: &[String], fmt: Format) -> Result<()> {
    let lib = Library::open_read(root)?;
    let policy = Policy::load(root)?;

    if keys {
        let Some(policy) = policy else {
            bail!("this library has no policy.toml - no facet authority to show");
        };
        let rows: Vec<Vec<String>> = policy
            .facets
            .iter()
            .map(|(k, rule)| {
                vec![
                    k.clone(),
                    if rule.values.is_empty() {
                        "open".into()
                    } else {
                        rule.values.join(", ")
                    },
                    rule.description.clone(),
                ]
            })
            .collect();
        emit(fmt, &["key", "values", "description"], &rows);
        return Ok(());
    }

    let filters = Filters::parse(filter_tokens, policy.as_ref())?;
    // Keep filter fragments in items scope via a subquery.
    let sql = format!(
        "SELECT path, key, value FROM facets \
         WHERE path IN (SELECT path FROM items{}) ORDER BY path, key",
        filters.where_sql()
    );
    let mut stmt = lib.conn.prepare(&sql)?;
    let rows: Vec<Vec<String>> = stmt
        .query_map(params_from_iter(filters.params()), |r| {
            Ok(vec![r.get(0)?, r.get(1)?, r.get(2)?])
        })?
        .collect::<Result<_, _>>()?;
    emit(fmt, &["path", "key", "value"], &rows);
    Ok(())
}

pub fn import(root: &Path, file: &Path) -> Result<()> {
    let lib = Library::open_write(root)?;
    let policy = Policy::load(root)?;
    let Some(policy) = policy else {
        bail!("refusing to import facets without a policy.toml authority in the library root");
    };

    let text =
        std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    let tx = lib.conn.unchecked_transaction()?;
    let (mut assigned, mut lines) = (0i64, 0i64);
    {
        let mut exists = tx.prepare("SELECT 1 FROM items WHERE path = ?1")?;
        let mut ins = tx.prepare("INSERT OR REPLACE INTO facets VALUES (?1, ?2, ?3)")?;
        for (no, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            lines += 1;
            let v: serde_json::Value = serde_json::from_str(line)
                .with_context(|| format!("{}:{}: bad JSON", file.display(), no + 1))?;
            let path = v["path"]
                .as_str()
                .with_context(|| format!("{}:{}: missing 'path'", file.display(), no + 1))?;
            if !exists.exists([path])? {
                bail!(
                    "{}:{}: '{}' is not a cataloged item",
                    file.display(),
                    no + 1,
                    path
                );
            }
            let obj = v["facets"].as_object().with_context(|| {
                format!("{}:{}: missing 'facets' object", file.display(), no + 1)
            })?;
            for (key, value) in obj {
                let value = value.as_str().with_context(|| {
                    format!(
                        "{}:{}: facet '{key}' must be a string",
                        file.display(),
                        no + 1
                    )
                })?;
                policy
                    .validate(key, value)
                    .with_context(|| format!("{}:{}", file.display(), no + 1))?;
                ins.execute([path, key.as_str(), value])?;
                assigned += 1;
            }
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO meta VALUES ('last_facet_import', ?1)",
        [now_utc()],
    )?;
    tx.commit()?;
    println!("imported {assigned} facet assignments across {lines} items");
    Ok(())
}
