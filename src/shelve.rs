//! Shelve: the write path. Hash first, dedup structurally, validate against
//! policy, land files through a staging area, and commit the catalog in one
//! transaction. Deposits that fail validation are quarantined into the
//! `_intake` collection - data is never turned away at the door.
//!
//! Promotion is re-shelving: depositing content whose only shelf copy sits
//! in `_intake` moves that item into the target collection instead of
//! ledgering it as a duplicate.

use crate::catalog::{now_utc, sha256_file, Library};
use crate::out::{emit, Format};
use crate::policy::Policy;
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub struct Options {
    pub collection: Option<String>,
    pub describe: Option<String>,
    pub profile: Option<String>,
    pub meta: Vec<String>,
    pub slip: Option<PathBuf>,
    pub kind: Option<String>,
    pub subdir: Option<String>,
    pub strict: bool,
    pub dry_run: bool,
}

#[derive(Deserialize, Default)]
struct Slip {
    collection: Option<String>,
    profile: Option<String>,
    #[serde(default)]
    facets: BTreeMap<String, String>,
}

enum Action {
    Shelve,
    Promote { from: String },
    Duplicate { canonical: String },
}

struct Item {
    src: PathBuf,
    name: String,
    sha256: String,
    bytes: i64,
    kind: Option<String>,
    action: Action,
}

pub fn run(root: &Path, inputs: &[PathBuf], opts: &Options, fmt: Format) -> Result<()> {
    let lib = Library::open_write(root)?;
    let policy = Policy::load(root)?;

    // Merge the slip (file) with flags; flags win.
    let slip: Slip = match &opts.slip {
        Some(p) => toml::from_str(
            &std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?,
        )
        .with_context(|| format!("parsing {}", p.display()))?,
        None => Slip::default(),
    };
    let collection = opts
        .collection
        .clone()
        .or(slip.collection)
        .context("no collection: pass --collection or provide one in the slip")?;
    let profile_name = opts.profile.clone().or(slip.profile);
    let mut facets: BTreeMap<String, String> = slip.facets;
    for m in &opts.meta {
        let (k, v) = m
            .split_once('=')
            .with_context(|| format!("bad --meta '{m}' (expected key=value)"))?;
        facets.insert(k.to_string(), v.to_string());
    }
    if let Some(policy) = &policy {
        for (k, v) in &facets {
            policy.validate(k, v)?;
        }
    } else if !facets.is_empty() {
        bail!("cannot attach facets: this library has no policy.toml authority");
    }

    // Collection must exist, or be created deliberately.
    let known: bool = lib.conn.query_row(
        "SELECT count(*) FROM collections WHERE name=?1",
        [&collection],
        |r| r.get::<_, i64>(0).map(|n| n > 0),
    )?;
    if !known && opts.describe.is_none() {
        bail!(
            "collection '{collection}' does not exist; describe the new shelf with --describe \"...\""
        );
    }

    // Gather files (directories recurse; dust never enters).
    let mut files: Vec<PathBuf> = Vec::new();
    for input in inputs {
        collect(input, &mut files)?;
    }
    if files.is_empty() {
        bail!("nothing to shelve");
    }

    // Hash-first: classify, dedup, or promote.
    let mut items: Vec<Item> = Vec::new();
    for src in files {
        let name = src
            .file_name()
            .and_then(|n| n.to_str())
            .with_context(|| format!("unusable file name: {}", src.display()))?
            .to_string();
        let sha = sha256_file(&src)?;
        let bytes = src.metadata()?.len() as i64;
        let existing: Option<(String, String)> = lib
            .conn
            .query_row(
                "SELECT path, collection FROM items WHERE sha256 = ?1",
                [&sha],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok();
        let action = match existing {
            Some((path, coll)) if coll == "_intake" => Action::Promote { from: path },
            Some((path, _)) => Action::Duplicate { canonical: path },
            None => Action::Shelve,
        };
        let kind = opts.kind.clone().or_else(|| {
            policy
                .as_ref()
                .and_then(|p| p.classify(&name).map(String::from))
        });
        items.push(Item {
            src,
            name,
            sha256: sha,
            bytes,
            kind,
            action,
        });
    }

    // Validate the deposit as a whole.
    let mut violations: Vec<String> = Vec::new();
    for it in &items {
        if it.kind.is_none() {
            violations.push(format!(
                "'{}' matches no [[kinds]] rule in policy (pass --kind to name it)",
                it.name
            ));
        }
    }
    if let (Some(pname), Some(policy)) = (&profile_name, &policy) {
        let profile = policy
            .profiles
            .get(pname)
            .with_context(|| format!("unknown profile '{pname}' (see: libr slip)"))?;
        for want in &profile.require_kinds {
            let present = items
                .iter()
                .any(|i| i.kind.as_deref() == Some(want.as_str()));
            if !present {
                violations.push(format!(
                    "profile '{pname}' requires a '{want}' in the deposit"
                ));
            }
        }
        for want in &profile.require_facets {
            if !facets.contains_key(want) {
                violations.push(format!(
                    "profile '{pname}' requires facet '{want}' (--meta {want}=...)"
                ));
            }
        }
    } else if profile_name.is_some() {
        bail!("profiles need a policy.toml in the library");
    }

    let quarantined = !violations.is_empty();
    if quarantined && opts.strict {
        for v in &violations {
            eprintln!("violation: {v}");
        }
        bail!("deposit refused under --strict; nothing was written");
    }

    let batch = now_utc().replace([':', '-'], "");
    let dest_collection = if quarantined {
        "_intake"
    } else {
        collection.as_str()
    };
    let dest_dir = if quarantined {
        format!("collections/_intake/{batch}")
    } else {
        match &opts.subdir {
            Some(s) => format!("collections/{collection}/{s}"),
            None => format!("collections/{collection}"),
        }
    };

    // Destination conflicts (same name, different content) are violations of
    // shelf immutability, not overwrites.
    for it in &items {
        if matches!(it.action, Action::Shelve) {
            let dest = root.join(&dest_dir).join(&it.name);
            if dest.exists() {
                bail!(
                    "'{}' already exists on the shelf with different content - shelves are immutable",
                    dest.display()
                );
            }
        }
    }

    // Report the plan.
    let mut rows: Vec<Vec<String>> = Vec::new();
    for it in &items {
        let (verb, detail) = match &it.action {
            Action::Shelve => ("shelve", format!("{dest_dir}/{}", it.name)),
            Action::Promote { from } => ("promote", format!("{from} -> {dest_dir}/{}", it.name)),
            Action::Duplicate { canonical } => ("duplicate", format!("already at {canonical}")),
        };
        rows.push(vec![
            it.name.clone(),
            verb.into(),
            it.kind.clone().unwrap_or_else(|| "?".into()),
            it.sha256[..12].into(),
            detail,
        ]);
    }
    emit(
        fmt,
        &["file", "action", "kind", "sha256", "destination"],
        &rows,
    );
    for v in &violations {
        eprintln!("violation: {v}");
    }
    if quarantined {
        eprintln!(
            "deposit is INCOMPLETE - landing in _intake/{batch}; fix and re-shelve to promote"
        );
    }
    if opts.dry_run {
        println!("dry run: nothing written");
        return Ok(());
    }

    // Two-phase landing: stage a verified copy inside the library volume,
    // then rename into place; the catalog commits last, in one transaction.
    let staging = root.join(".staging").join(&batch);
    std::fs::create_dir_all(&staging)?;
    let mut landed: Vec<(String, &Item)> = Vec::new();
    for it in &items {
        if matches!(it.action, Action::Duplicate { .. }) {
            continue;
        }
        let rel = format!("{dest_dir}/{}", it.name);
        let dest = root.join(&rel);
        std::fs::create_dir_all(dest.parent().unwrap())?;
        match &it.action {
            Action::Promote { from } => {
                std::fs::rename(root.join(from), &dest)
                    .with_context(|| format!("promoting {from}"))?;
            }
            _ => {
                let stage = staging.join(&it.name);
                clone_or_copy(&it.src, &stage)?;
                let staged_sha = sha256_file(&stage)?;
                if staged_sha != it.sha256 {
                    bail!(
                        "staging copy of '{}' does not match its source hash",
                        it.name
                    );
                }
                std::fs::rename(&stage, &dest)?;
            }
        }
        landed.push((rel, it));
    }
    let _ = std::fs::remove_dir_all(&staging);

    let tx = lib.conn.unchecked_transaction()?;
    if !known {
        tx.execute(
            "INSERT INTO collections VALUES (?1, ?2)",
            [&collection, opts.describe.as_deref().unwrap_or("")],
        )?;
    }
    if quarantined {
        tx.execute(
            "INSERT OR IGNORE INTO collections VALUES ('_intake', 'quarantine: deposits awaiting completion')",
            [],
        )?;
    }
    for (rel, it) in &landed {
        match &it.action {
            Action::Promote { from } => {
                tx.execute(
                    "UPDATE items SET path=?1, collection=?2 WHERE path=?3",
                    [rel, dest_collection, from],
                )?;
                tx.execute("UPDATE facets SET path=?1 WHERE path=?2", [rel, from])?;
                tx.execute(
                    "DELETE FROM facets WHERE path=?1 AND key='status' AND value='incomplete'",
                    [rel],
                )?;
            }
            _ => {
                tx.execute(
                    "INSERT INTO items VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    rusqlite::params![
                        rel,
                        dest_collection,
                        it.kind.as_deref().unwrap_or("other"),
                        it.bytes,
                        it.sha256,
                        format!("shelved:{}", it.src.display()),
                    ],
                )?;
            }
        }
        for (k, v) in &facets {
            tx.execute(
                "INSERT OR REPLACE INTO facets VALUES (?1, ?2, ?3)",
                [rel, k, v],
            )?;
        }
        if quarantined {
            tx.execute(
                "INSERT OR REPLACE INTO facets VALUES (?1, 'status', 'incomplete')",
                [rel],
            )?;
        }
    }
    for it in &items {
        if let Action::Duplicate { canonical } = &it.action {
            tx.execute(
                "INSERT INTO dedup_ledger VALUES (?1, 'content already shelved (hash match at deposit)', ?2)",
                [&it.src.display().to_string(), canonical],
            )?;
        }
    }
    tx.execute(
        "INSERT OR REPLACE INTO meta VALUES ('last_shelved', ?1)",
        [now_utc()],
    )?;
    tx.commit()?;

    let dups = items
        .iter()
        .filter(|i| matches!(i.action, Action::Duplicate { .. }))
        .count();
    println!(
        "shelved {} item(s){}{}",
        landed.len(),
        if dups > 0 {
            format!(", {dups} duplicate(s) ledgered")
        } else {
            String::new()
        },
        if quarantined {
            " [QUARANTINED in _intake]"
        } else {
            ""
        }
    );
    Ok(())
}

pub fn slip(root: &Path, profile: &str) -> Result<()> {
    let policy = Policy::load(root)?.context("this library has no policy.toml")?;
    if profile == "list" || profile.is_empty() {
        for (name, p) in &policy.profiles {
            println!("{name}: {}", p.description);
        }
        return Ok(());
    }
    let p = policy.profiles.get(profile).with_context(|| {
        let names: Vec<&str> = policy.profiles.keys().map(String::as_str).collect();
        format!(
            "unknown profile '{profile}' (available: {})",
            names.join(", ")
        )
    })?;
    println!("# Deposit slip - profile '{profile}': {}", p.description);
    println!("# Fill in and shelve with: libr shelve <files> --slip this-file.toml");
    println!("collection = \"\"");
    println!("profile = \"{profile}\"");
    println!();
    println!("[facets]");
    for key in &p.require_facets {
        let hint = policy
            .facets
            .get(key)
            .map(|r| {
                if r.values.is_empty() {
                    r.description.clone()
                } else {
                    format!("one of: {}", r.values.join(", "))
                }
            })
            .unwrap_or_default();
        println!("{key} = \"\"  # {hint}");
    }
    if !p.require_kinds.is_empty() {
        println!();
        println!(
            "# This deposit must include: {}",
            p.require_kinds.join(", ")
        );
    }
    Ok(())
}

fn collect(input: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    if input.is_file() {
        let name = input.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !(name.starts_with("._") || name == ".DS_Store") {
            out.push(input.to_path_buf());
        }
        return Ok(());
    }
    if input.is_dir() {
        let mut entries: Vec<_> = std::fs::read_dir(input)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|e| e.path());
        for e in entries {
            collect(&e.path(), out)?;
        }
        return Ok(());
    }
    bail!("no such file: {}", input.display());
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
