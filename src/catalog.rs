//! The catalog is the single source of truth. This module owns opening it,
//! versioning it, and the invariants around what the librarian may touch.

use anyhow::{bail, Context, Result};
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};

pub const SCHEMA_VERSION: i64 = 3;

pub struct Library {
    pub root: PathBuf,
    pub conn: Connection,
}

impl Library {
    /// Open an adopted library for reading. Refuses unadopted catalogs so
    /// that every other verb can assume the librarian tables exist.
    pub fn open_read(root: &Path) -> Result<Self> {
        let db = root.join("catalog.db");
        if !db.is_file() {
            bail!("no catalog at {} - is this a library?", db.display());
        }
        let conn = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .with_context(|| format!("opening {}", db.display()))?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < SCHEMA_VERSION {
            bail!(
                "catalog at {} is not adopted (user_version {}). Run: libr adopt",
                db.display(),
                version
            );
        }
        Ok(Self {
            root: root.to_path_buf(),
            conn,
        })
    }

    /// Open read-write (adopt and, later, shelve).
    pub fn open_write(root: &Path) -> Result<Self> {
        let db = root.join("catalog.db");
        if !db.is_file() {
            bail!("no catalog at {} - is this a library?", db.display());
        }
        let conn = Connection::open(&db).with_context(|| format!("opening {}", db.display()))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Ok(Self {
            root: root.to_path_buf(),
            conn,
        })
    }

    /// Where deep-storage archives live: the library's parent directory.
    pub fn deep_storage_dir(&self) -> PathBuf {
        self.root
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.root.clone())
    }

    /// Retrieval cache for deep-storage extractions.
    pub fn cache_dir(&self) -> PathBuf {
        self.root.join(".cache")
    }

    pub fn meta_get(&self, key: &str) -> Result<Option<String>> {
        let v = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                e => Err(e),
            })?;
        Ok(v)
    }
}

pub fn now_utc() -> String {
    // RFC3339-ish UTC timestamp without pulling in chrono.
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = secs / 86_400;
    let (h, m, s) = ((secs / 3600) % 24, (secs / 60) % 60, secs % 60);
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

/// Stream-hash a file to a lowercase hex sha256.
pub fn sha256_file(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut f = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h)?;
    Ok(format!("{:x}", h.finalize()))
}
