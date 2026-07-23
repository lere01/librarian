//! Adoption: the librarian takes responsibility for an existing catalog.
//! Creates its own tables (meta, deep_members), stamps the schema version,
//! and optionally indexes deep-storage archive members so deep storage is
//! queryable and fetchable by name.

use crate::catalog::{now_utc, Library, SCHEMA_VERSION};
use anyhow::{bail, Context, Result};
use std::io::BufReader;
use std::path::Path;

pub fn run(root: &Path, index_archives: &[String]) -> Result<()> {
    let lib = Library::open_write(root)?;

    // The librarian adopts catalogs, it does not invent them: the core
    // tables must already exist (or be created by a future `libr init`).
    for table in ["collections", "items", "dedup_ledger", "deep_storage"] {
        let n: i64 = lib.conn.query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
            [table],
            |r| r.get(0),
        )?;
        if n == 0 {
            bail!("catalog is missing core table '{table}' - not a library catalog");
        }
    }

    // Additive migrations, keyed on user_version. v1: librarian tables;
    // v2: the facet system.
    lib.conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT);
         CREATE TABLE IF NOT EXISTS deep_members(
             archive TEXT NOT NULL,
             member TEXT NOT NULL,
             PRIMARY KEY(archive, member));
         CREATE INDEX IF NOT EXISTS idx_deep_member ON deep_members(member);
         CREATE TABLE IF NOT EXISTS facets(
             path TEXT NOT NULL,
             key TEXT NOT NULL,
             value TEXT NOT NULL,
             PRIMARY KEY(path, key));
         CREATE INDEX IF NOT EXISTS idx_facets_kv ON facets(key, value);
         CREATE TABLE IF NOT EXISTS collection_facets(
             collection TEXT NOT NULL,
             key TEXT NOT NULL,
             value TEXT NOT NULL,
             PRIMARY KEY(collection, key));
         CREATE TABLE IF NOT EXISTS releases(
             id INTEGER PRIMARY KEY,
             created_at TEXT NOT NULL,
             filters TEXT NOT NULL,
             out TEXT NOT NULL,
             items INTEGER NOT NULL,
             bytes INTEGER NOT NULL,
             manifest_sha256 TEXT NOT NULL);",
    )?;

    // FTS5 sidecar over items, kept in sync by triggers so the write path
    // never has to know about it. Bundled SQLite ships FTS5; if a foreign
    // build lacks it, search falls back to LIKE and this is a no-op.
    let fts = lib.conn.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS items_fts
             USING fts5(path, source, content='items', content_rowid='rowid');
         CREATE TRIGGER IF NOT EXISTS items_fts_ins AFTER INSERT ON items BEGIN
             INSERT INTO items_fts(rowid, path, source)
             VALUES (new.rowid, new.path, new.source);
         END;
         CREATE TRIGGER IF NOT EXISTS items_fts_del AFTER DELETE ON items BEGIN
             INSERT INTO items_fts(items_fts, rowid, path, source)
             VALUES ('delete', old.rowid, old.path, old.source);
         END;
         CREATE TRIGGER IF NOT EXISTS items_fts_upd AFTER UPDATE ON items BEGIN
             INSERT INTO items_fts(items_fts, rowid, path, source)
             VALUES ('delete', old.rowid, old.path, old.source);
             INSERT INTO items_fts(rowid, path, source)
             VALUES (new.rowid, new.path, new.source);
         END;",
    );
    match fts {
        Ok(()) => {
            // count(*) on an external-content FTS table reads the content
            // table, so it cannot detect an unbuilt index; a meta flag
            // guards the one-time (idempotent) rebuild instead.
            let built: i64 =
                lib.conn
                    .query_row("SELECT count(*) FROM meta WHERE key='fts_built'", [], |r| {
                        r.get(0)
                    })?;
            if built == 0 {
                lib.conn
                    .execute_batch("INSERT INTO items_fts(items_fts) VALUES('rebuild');")?;
                lib.conn.execute(
                    "INSERT OR REPLACE INTO meta VALUES ('fts_built', ?1)",
                    [now_utc()],
                )?;
            }
        }
        Err(e) => eprintln!("note: FTS5 unavailable ({e}); search will use LIKE"),
    }

    let version: i64 = lib
        .conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version < SCHEMA_VERSION {
        lib.conn
            .pragma_update(None, "user_version", SCHEMA_VERSION)?;
        if version == 0 {
            lib.conn.execute(
                "INSERT OR REPLACE INTO meta VALUES ('adopted_at', ?1)",
                [now_utc()],
            )?;
            println!("adopted: {} (schema v{})", root.display(), SCHEMA_VERSION);
        } else {
            println!("migrated: schema v{version} -> v{SCHEMA_VERSION}");
        }
    } else {
        println!("already adopted (schema v{version})");
    }

    for archive in index_archives {
        index_archive(&lib, archive)?;
    }
    Ok(())
}

fn index_archive(lib: &Library, archive: &str) -> Result<()> {
    let path = lib.deep_storage_dir().join(archive);
    if !path.is_file() {
        bail!("archive not found: {}", path.display());
    }
    let file = std::fs::File::open(&path).with_context(|| format!("opening {}", path.display()))?;
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(BufReader::new(file)));
    let tx = lib.conn.unchecked_transaction()?;
    let mut n = 0i64;
    {
        let mut ins = tx.prepare("INSERT OR IGNORE INTO deep_members VALUES (?1, ?2)")?;
        for entry in ar.entries()? {
            let entry = entry?;
            if entry.header().entry_type().is_dir() {
                continue;
            }
            let member = entry.path()?.to_string_lossy().into_owned();
            // Filesystem dust is not library material: AppleDouble resource
            // forks and Finder metadata never make the index.
            let base = member.rsplit('/').next().unwrap_or(&member);
            if base.starts_with("._") || base == ".DS_Store" {
                continue;
            }
            n += ins.execute([archive, member.as_str()])? as i64;
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO meta VALUES (?1, ?2)",
        [format!("indexed:{archive}"), now_utc()],
    )?;
    tx.commit()?;
    println!("indexed {archive}: {n} new members");
    Ok(())
}
