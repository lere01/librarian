//! Release: the lending desk. Assemble a filtered set of shelf items into
//! an output directory with a signed manifest, and record the loan. The
//! manifest is a consumer's reproducibility story: exactly which bytes, by
//! hash, left the library and when.

use crate::catalog::{now_utc, sha256_file, Library};
use crate::filters::Filters;
use crate::out::human_bytes;
use crate::policy::Policy;
use anyhow::{bail, Context, Result};
use rusqlite::params_from_iter;
use std::path::Path;

pub fn run(root: &Path, filter_tokens: &[String], out: &Path, everything: bool) -> Result<()> {
    let lib = Library::open_write(root)?;
    let policy = Policy::load(root)?;
    if filter_tokens.is_empty() && !everything {
        bail!("refusing to release the whole library without --everything; pass filters");
    }
    let filters = Filters::parse(filter_tokens, policy.as_ref())?;

    let sql = format!(
        "SELECT path, collection, kind, bytes, sha256 FROM items{} ORDER BY path",
        filters.where_sql()
    );
    let mut stmt = lib.conn.prepare(&sql)?;
    let items: Vec<(String, String, String, i64, String)> = stmt
        .query_map(params_from_iter(filters.params()), |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<Result<_, _>>()?;
    drop(stmt);
    if items.is_empty() {
        bail!("no items match; nothing to release");
    }

    if out.exists() && std::fs::read_dir(out)?.next().is_some() {
        bail!(
            "output directory {} is not empty - releases never clobber",
            out.display()
        );
    }
    std::fs::create_dir_all(out)?;

    let mut manifest_items = Vec::new();
    let mut total: i64 = 0;
    for (path, collection, kind, bytes, sha) in &items {
        let src = root.join(path);
        let dest = out.join(path);
        std::fs::create_dir_all(dest.parent().unwrap())?;
        clone_or_copy(&src, &dest)?;
        let landed = sha256_file(&dest)?;
        if &landed != sha {
            bail!("released copy of '{path}' does not match the catalog hash - aborting");
        }
        let facets: Vec<(String, String)> = lib
            .conn
            .prepare("SELECT key, value FROM facets WHERE path = ?1 ORDER BY key")?
            .query_map([path], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut fmap = serde_json::Map::new();
        for (k, v) in facets {
            fmap.insert(k, serde_json::Value::String(v));
        }
        total += bytes;
        manifest_items.push(serde_json::json!({
            "path": path,
            "collection": collection,
            "kind": kind,
            "bytes": bytes,
            "sha256": sha,
            "facets": fmap,
        }));
    }

    let catalog_version: i64 = lib
        .conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let manifest = serde_json::json!({
        "schema": "libr-release-v1",
        "created_at": now_utc(),
        "catalog_version": catalog_version,
        "filters": filter_tokens,
        "item_count": manifest_items.len(),
        "total_bytes": total,
        "items": manifest_items,
    });
    let manifest_path = out.join("manifest.json");
    std::fs::write(&manifest_path, serde_json::to_string_pretty(&manifest)?)
        .with_context(|| format!("writing {}", manifest_path.display()))?;
    let manifest_sha = sha256_file(&manifest_path)?;

    lib.conn.execute(
        "INSERT INTO releases (created_at, filters, out, items, bytes, manifest_sha256)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![
            now_utc(),
            filter_tokens.join(" "),
            out.display().to_string(),
            manifest_items.len() as i64,
            total,
            manifest_sha,
        ],
    )?;

    println!(
        "released {} item(s), {} -> {} (manifest sha256 {})",
        manifest_items.len(),
        human_bytes(total),
        out.display(),
        &manifest_sha[..12],
    );
    Ok(())
}

fn clone_or_copy(src: &Path, dest: &Path) -> Result<()> {
    let cloned = std::process::Command::new("cp")
        .arg("-c")
        .arg(src)
        .arg(dest)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !cloned {
        std::fs::copy(src, dest)
            .with_context(|| format!("copying {} -> {}", src.display(), dest.display()))?;
    }
    Ok(())
}
