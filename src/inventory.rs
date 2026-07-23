//! Read verbs: collections, inventory, summary, query.

use crate::catalog::Library;
use crate::filters::Filters;
use crate::out::{emit, human_bytes, Format};
use anyhow::{bail, Result};
use rusqlite::params_from_iter;
use std::path::Path;

pub fn collections(root: &Path, fmt: Format) -> Result<()> {
    let lib = Library::open_read(root)?;
    let mut stmt = lib.conn.prepare(
        "SELECT c.name, COALESCE(count(i.path), 0), COALESCE(sum(i.bytes), 0), c.description
         FROM collections c LEFT JOIN items i ON i.collection = c.name
         GROUP BY c.name ORDER BY c.name",
    )?;
    let rows: Vec<Vec<String>> = stmt
        .query_map([], |r| {
            Ok(vec![
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?.to_string(),
                human_bytes(r.get::<_, i64>(2)?),
                r.get::<_, String>(3)?,
            ])
        })?
        .collect::<Result<_, _>>()?;
    emit(fmt, &["collection", "items", "size", "description"], &rows);
    Ok(())
}

pub fn inventory(root: &Path, filter_tokens: &[String], fmt: Format) -> Result<()> {
    let lib = Library::open_read(root)?;
    let policy = crate::policy::Policy::load(root)?;
    let filters = Filters::parse(filter_tokens, policy.as_ref())?;
    let sql = format!(
        "SELECT i.path, i.collection, i.kind, i.bytes, i.sha256, i.source,
                COALESCE((SELECT group_concat(f.key || '=' || f.value, ' ')
                          FROM facets f WHERE f.path = i.path), '')
         FROM items i{} ORDER BY i.path",
        filters.where_sql()
    );
    let mut stmt = lib.conn.prepare(&sql)?;
    let rows: Vec<Vec<String>> = stmt
        .query_map(params_from_iter(filters.params()), |r| {
            Ok(vec![
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?.to_string(),
                r.get::<_, String>(4)?[..12].to_string(),
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            ])
        })?
        .collect::<Result<_, _>>()?;
    emit(
        fmt,
        &[
            "path",
            "collection",
            "kind",
            "bytes",
            "sha256",
            "source",
            "facets",
        ],
        &rows,
    );
    Ok(())
}

pub fn summary(root: &Path, fmt: Format) -> Result<()> {
    let lib = Library::open_read(root)?;
    let mut rows: Vec<Vec<String>> = Vec::new();

    let (items, bytes): (i64, i64) = lib.conn.query_row(
        "SELECT count(*), COALESCE(sum(bytes),0) FROM items",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    rows.push(vec![
        "items on shelf".into(),
        format!("{items} ({})", human_bytes(bytes)),
    ]);

    let mut stmt = lib
        .conn
        .prepare("SELECT kind, count(*) FROM items GROUP BY kind ORDER BY count(*) DESC")?;
    let kinds: Vec<(String, i64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (kind, n) in kinds {
        rows.push(vec![format!("  {kind}"), n.to_string()]);
    }

    let deep: i64 = lib
        .conn
        .query_row("SELECT count(*) FROM deep_members", [], |r| r.get(0))
        .unwrap_or(0);
    rows.push(vec![
        "deep-storage members indexed".into(),
        deep.to_string(),
    ]);

    let ledger: i64 = lib
        .conn
        .query_row("SELECT count(*) FROM dedup_ledger", [], |r| r.get(0))?;
    rows.push(vec!["dedup ledger entries".into(), ledger.to_string()]);

    let intake: i64 = lib
        .conn
        .query_row(
            "SELECT count(*) FROM items WHERE collection = '_intake'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    if intake > 0 {
        rows.push(vec![
            "ATTENTION: items in _intake".into(),
            intake.to_string(),
        ]);
    }

    for key in ["adopted_at", "last_verified", "last_verified_result"] {
        if let Some(v) = lib.meta_get(key)? {
            rows.push(vec![key.into(), v]);
        }
    }
    emit(fmt, &["measure", "value"], &rows);
    Ok(())
}

/// Full-text search over item paths and sources (FTS5 when available,
/// LIKE otherwise). Terms pass through to MATCH, so prefix* and AND/OR work.
pub fn search(root: &Path, terms: &str, fmt: Format) -> Result<()> {
    let lib = Library::open_read(root)?;
    let has_fts: bool = lib
        .conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name='items_fts'",
            [],
            |r| r.get::<_, i64>(0).map(|n| n > 0),
        )
        .unwrap_or(false);
    // Bare tokens with '.', '-', '/' are FTS5 syntax errors; quote each
    // term unless the user is already writing quoted/operator syntax.
    let match_expr = if terms.contains('"') {
        terms.to_string()
    } else {
        terms
            .split_whitespace()
            .map(|t| match t {
                "AND" | "OR" | "NOT" => t.to_string(),
                _ if t.ends_with('*') && t.len() > 1 => {
                    format!("\"{}\"*", t[..t.len() - 1].replace('"', "\"\""))
                }
                _ => format!("\"{}\"", t.replace('"', "\"\"")),
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let (sql, param) = if has_fts {
        (
            "SELECT i.path, i.collection, i.kind FROM items i
             WHERE i.rowid IN (SELECT rowid FROM items_fts WHERE items_fts MATCH ?1)
             ORDER BY i.path",
            match_expr,
        )
    } else {
        (
            "SELECT path, collection, kind FROM items
             WHERE path LIKE ?1 OR source LIKE ?1 ORDER BY path",
            format!("%{terms}%"),
        )
    };
    let mut stmt = lib.conn.prepare(sql)?;
    let rows: Vec<Vec<String>> = stmt
        .query_map([param], |r| Ok(vec![r.get(0)?, r.get(1)?, r.get(2)?]))
        .map_err(|e| anyhow::anyhow!("bad search terms: {e}"))?
        .collect::<Result<_, _>>()?;
    emit(fmt, &["path", "collection", "kind"], &rows);
    Ok(())
}

pub fn query(root: &Path, sql: &str, fmt: Format) -> Result<()> {
    let lib = Library::open_read(root)?; // read-only connection: writes fail at the driver
    let mut stmt = match lib.conn.prepare(sql) {
        Ok(s) => s,
        Err(e) => bail!("bad query: {e}"),
    };
    let headers: Vec<String> = stmt.column_names().iter().map(|s| s.to_string()).collect();
    let ncols = headers.len();
    let rows: Vec<Vec<String>> = stmt
        .query_map([], |r| {
            let mut row = Vec::with_capacity(ncols);
            for i in 0..ncols {
                let v: rusqlite::types::Value = r.get(i)?;
                row.push(match v {
                    rusqlite::types::Value::Null => String::new(),
                    rusqlite::types::Value::Integer(i) => i.to_string(),
                    rusqlite::types::Value::Real(f) => f.to_string(),
                    rusqlite::types::Value::Text(s) => s,
                    rusqlite::types::Value::Blob(b) => format!("<{} bytes>", b.len()),
                });
            }
            Ok(row)
        })?
        .collect::<Result<_, _>>()?;
    let header_refs: Vec<&str> = headers.iter().map(String::as_str).collect();
    emit(fmt, &header_refs, &rows);
    Ok(())
}
