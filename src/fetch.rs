//! Fetch: resolve a request to real bytes. Shelf items resolve to their
//! paths (or copies); deep-storage members are extracted into a bounded,
//! reusable cache. Consumers never receive a path inside a tarball.

use crate::catalog::Library;
use crate::filters::Filters;
use crate::out::{emit, Format};
use anyhow::{bail, Context, Result};
use rusqlite::params_from_iter;
use std::io::BufReader;
use std::path::{Path, PathBuf};

const CACHE_CAP_BYTES: u64 = 2 * 1024 * 1024 * 1024;

pub fn run(
    root: &Path,
    target: &[String],
    into: Option<&Path>,
    all: bool,
    fmt: Format,
) -> Result<()> {
    let lib = Library::open_read(root)?;
    if target.is_empty() {
        bail!("fetch needs a target: a catalog path, sha256 prefix, filters, or deep:<member>");
    }

    // Deep-storage request?
    if target.len() == 1 && target[0].starts_with("deep:") {
        let needle = &target[0][5..];
        let path = fetch_deep(&lib, needle)?;
        return deliver(vec![path], into, fmt);
    }

    // Filters or direct reference.
    let matches: Vec<String> = if target.iter().any(|t| t.contains('=')) {
        let policy = crate::policy::Policy::load(root)?;
        let filters = Filters::parse(target, policy.as_ref())?;
        let sql = format!(
            "SELECT path FROM items{} ORDER BY path",
            filters.where_sql()
        );
        let mut stmt = lib.conn.prepare(&sql)?;
        let found: Vec<String> = stmt
            .query_map(params_from_iter(filters.params()), |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        found
    } else {
        let t = &target[0];
        let mut stmt = lib.conn.prepare(
            "SELECT path FROM items WHERE path = ?1 OR sha256 LIKE ?2 OR path LIKE ?3 ORDER BY path",
        )?;
        let found: Vec<String> = stmt
            .query_map([t.clone(), format!("{t}%"), format!("%{t}%")], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        found
    };

    match matches.len() {
        0 => bail!(
            "no item matches; try `libr inventory path~=...` or deep:<member> for deep storage"
        ),
        1 => {}
        n if !all => {
            let shown: Vec<Vec<String>> =
                matches.iter().take(20).map(|p| vec![p.clone()]).collect();
            emit(fmt, &["candidate"], &shown);
            bail!("{n} items match; refine the request or pass --all");
        }
        _ => {}
    }
    let paths = matches.iter().map(|m| lib.root.join(m)).collect();
    deliver(paths, into, fmt)
}

fn deliver(paths: Vec<PathBuf>, into: Option<&Path>, fmt: Format) -> Result<()> {
    let mut rows = Vec::new();
    for p in paths {
        let final_path = if let Some(dir) = into {
            std::fs::create_dir_all(dir)?;
            let dest = dir.join(p.file_name().context("path has no file name")?);
            clone_or_copy(&p, &dest)?;
            dest
        } else {
            p
        };
        rows.push(vec![final_path.display().to_string()]);
    }
    emit(fmt, &["path"], &rows);
    Ok(())
}

/// APFS clonefile when possible (same volume), byte-copy otherwise.
fn clone_or_copy(src: &Path, dest: &Path) -> Result<()> {
    if dest.exists() {
        std::fs::remove_file(dest)?;
    }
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

fn fetch_deep(lib: &Library, needle: &str) -> Result<PathBuf> {
    let mut stmt = lib
        .conn
        .prepare("SELECT archive, member FROM deep_members WHERE member LIKE ?1 ORDER BY member")?;
    let hits: Vec<(String, String)> = stmt
        .query_map([format!("%{needle}%")], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let (archive, member) = match hits.len() {
        0 => bail!("no deep-storage member matches '{needle}' (is the archive indexed? libr adopt --index-archive <name>)"),
        1 => hits.into_iter().next().unwrap(),
        n => {
            for (a, m) in hits.iter().take(15) {
                eprintln!("  {a}: {m}");
            }
            bail!("{n} deep-storage members match '{needle}'; be more specific");
        }
    };

    let cached = lib.cache_dir().join("deep").join(&archive).join(&member);
    if cached.is_file() {
        touch(&cached);
        return Ok(cached);
    }

    let archive_path = lib.deep_storage_dir().join(&archive);
    let file = std::fs::File::open(&archive_path)
        .with_context(|| format!("opening deep-storage archive {}", archive_path.display()))?;
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(BufReader::new(file)));
    let mut found = false;
    for entry in ar.entries()? {
        let mut entry = entry?;
        if entry.path()?.to_string_lossy() == member {
            std::fs::create_dir_all(cached.parent().unwrap())?;
            entry.unpack(&cached)?;
            found = true;
            break;
        }
    }
    if !found {
        bail!(
            "member '{member}' indexed but not present in {archive} - re-run adopt --index-archive"
        );
    }
    prune_cache(&lib.cache_dir(), CACHE_CAP_BYTES)?;
    Ok(cached)
}

fn touch(p: &Path) {
    let _ = std::process::Command::new("touch").arg(p).status();
}

/// Keep the retrieval cache under the cap by evicting oldest-modified first.
fn prune_cache(cache: &Path, cap: u64) -> Result<()> {
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = Vec::new();
    let mut stack = vec![cache.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(md) = p.metadata() {
                files.push((md.modified().unwrap_or(std::time::UNIX_EPOCH), md.len(), p));
            }
        }
    }
    let mut total: u64 = files.iter().map(|(_, s, _)| s).sum();
    if total <= cap {
        return Ok(());
    }
    files.sort_by_key(|(t, _, _)| *t);
    for (_, size, p) in files {
        if total <= cap {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            total -= size;
        }
    }
    Ok(())
}
