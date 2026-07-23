//! Integrity audit: re-hash shelf items against the catalog. The catalog's
//! sha256 is the reference; disagreement is a finding, never auto-repaired.

use crate::catalog::{now_utc, sha256_file, Library};
use crate::out::{emit, Format};
use anyhow::{bail, Result};
use rand::seq::SliceRandom;
use std::path::Path;

pub fn run(root: &Path, sample: Option<usize>, full: bool, fmt: Format) -> Result<()> {
    let lib = Library::open_read(root)?;
    let mut stmt = lib
        .conn
        .prepare("SELECT path, sha256, bytes FROM items ORDER BY path")?;
    let mut items: Vec<(String, String, i64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;

    if let Some(n) = sample {
        let mut rng = rand::rng();
        items.shuffle(&mut rng);
        items.truncate(n);
    } else if !full {
        bail!("choose --sample N or --full");
    }

    let total = items.len();
    let mut findings: Vec<Vec<String>> = Vec::new();
    for (rel, expected, bytes) in items {
        let p = lib.root.join(&rel);
        if !p.is_file() {
            findings.push(vec![rel, "MISSING".into(), String::new()]);
            continue;
        }
        let size = p.metadata()?.len() as i64;
        if size != bytes {
            findings.push(vec![
                rel,
                "SIZE-MISMATCH".into(),
                format!("{size} != {bytes}"),
            ]);
            continue;
        }
        let actual = sha256_file(&p)?;
        if actual != expected {
            findings.push(vec![rel, "HASH-MISMATCH".into(), actual[..12].to_string()]);
        }
    }

    let result = format!(
        "{}/{} verified, {} finding(s)",
        total - findings.len(),
        total,
        findings.len()
    );
    if full {
        // Verification stamps are worth a write even on a read verb.
        let w = Library::open_write(root)?;
        w.conn.execute(
            "INSERT OR REPLACE INTO meta VALUES ('last_verified', ?1)",
            [now_utc()],
        )?;
        w.conn.execute(
            "INSERT OR REPLACE INTO meta VALUES ('last_verified_result', ?1)",
            [&result],
        )?;
    }
    if findings.is_empty() {
        println!("ok: {result}");
        Ok(())
    } else {
        emit(fmt, &["path", "finding", "detail"], &findings);
        bail!("verification failed: {result}");
    }
}
