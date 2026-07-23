//! Golden tests against a synthetic fixture library: a parent directory
//! playing the role of data_backups (deep-storage archives) containing a
//! library/ with shelved files and a hand-built v0 catalog. Every test
//! drives the real binary.

use sha2::Digest;
use std::path::PathBuf;
use std::process::{Command, Output};

struct Fixture {
    _tmp: tempfile::TempDir,
    library: PathBuf,
}

fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", sha2::Sha256::digest(bytes))
}

fn build_fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let parent = tmp.path();
    let library = parent.join("library");
    let alpha = library.join("collections/alpha");
    let beta = library.join("collections/beta");
    std::fs::create_dir_all(&alpha).unwrap();
    std::fs::create_dir_all(&beta).unwrap();

    let files: [(&str, &[u8], &str, &str); 3] = [
        ("collections/alpha/a.txt", b"hello world\n", "alpha", "doc"),
        (
            "collections/alpha/net_model.pt",
            b"\x00\x01fakeweights",
            "alpha",
            "model-checkpoint",
        ),
        (
            "collections/beta/b.json",
            br#"{"x":1}"#,
            "beta",
            "result-json",
        ),
    ];
    for (rel, bytes, _, _) in &files {
        std::fs::write(library.join(rel), bytes).unwrap();
    }

    let conn = rusqlite::Connection::open(library.join("catalog.db")).unwrap();
    conn.execute_batch(
        "CREATE TABLE collections(name TEXT PRIMARY KEY, description TEXT);
         CREATE TABLE items(path TEXT PRIMARY KEY, collection TEXT, kind TEXT,
                            bytes INTEGER, sha256 TEXT, source TEXT);
         CREATE TABLE dedup_ledger(excluded TEXT, reason TEXT, canonical TEXT);
         CREATE TABLE deep_storage(archive TEXT, member_pattern TEXT, contents TEXT, retrieval TEXT);",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO collections VALUES ('alpha', 'first shelf')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO collections VALUES ('beta', 'second shelf')",
        [],
    )
    .unwrap();
    for (rel, bytes, coll, kind) in &files {
        conn.execute(
            "INSERT INTO items VALUES (?1, ?2, ?3, ?4, ?5, 'fixture')",
            rusqlite::params![rel, coll, kind, bytes.len() as i64, sha256(bytes)],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO deep_storage VALUES ('deep.tar.gz', 'stuff/*', 'test members', 'tar -xzf deep.tar.gz <member>')",
        [],
    )
    .unwrap();
    drop(conn);

    // Deep-storage archive next to the library.
    let gz = flate2::write::GzEncoder::new(
        std::fs::File::create(parent.join("deep.tar.gz")).unwrap(),
        flate2::Compression::default(),
    );
    let mut tarb = tar::Builder::new(gz);
    let payload = b"buried treasure\n";
    let mut header = tar::Header::new_gnu();
    header.set_size(payload.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    tarb.append_data(&mut header, "stuff/deep1.txt", payload.as_slice())
        .unwrap();
    tarb.into_inner().unwrap().finish().unwrap();

    Fixture { _tmp: tmp, library }
}

fn libr(fixture: &Fixture, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_libr"))
        .arg("--library")
        .arg(&fixture.library)
        .args(args)
        .output()
        .unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn adopt(fixture: &Fixture) {
    let o = libr(fixture, &["adopt"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn refuses_unadopted_catalog() {
    let f = build_fixture();
    let o = libr(&f, &["inventory"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("adopt"));
}

#[test]
fn adopt_is_idempotent_and_stamps() {
    let f = build_fixture();
    adopt(&f);
    let o = libr(&f, &["adopt"]);
    assert!(o.status.success());
    assert!(stdout(&o).contains("already adopted"));
    let conn = rusqlite::Connection::open(f.library.join("catalog.db")).unwrap();
    let v: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(v, 3);
    let adopted: String = conn
        .query_row("SELECT value FROM meta WHERE key='adopted_at'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(adopted.contains('T'));
}

#[test]
fn inventory_filters_and_json() {
    let f = build_fixture();
    adopt(&f);
    let o = libr(
        &f,
        &["--format", "json", "inventory", "kind=model-checkpoint"],
    );
    assert!(o.status.success());
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let arr = v.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["path"], "collections/alpha/net_model.pt");

    let o = libr(&f, &["--format", "json", "inventory", "path~=json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1);

    let o = libr(&f, &["inventory", "nonsense=1"]);
    assert!(!o.status.success());
}

#[test]
fn collections_and_summary() {
    let f = build_fixture();
    adopt(&f);
    let o = libr(&f, &["--format", "json", "collections"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 2);

    let o = libr(&f, &["summary"]);
    assert!(o.status.success());
    assert!(stdout(&o).contains("items on shelf"));
}

#[test]
fn query_is_read_only() {
    let f = build_fixture();
    adopt(&f);
    let o = libr(
        &f,
        &[
            "--format",
            "json",
            "query",
            "SELECT count(*) AS n FROM items",
        ],
    );
    assert!(o.status.success());
    assert!(stdout(&o).contains("\"n\": \"3\""));

    let o = libr(&f, &["query", "DELETE FROM items"]);
    assert!(!o.status.success());
}

#[test]
fn fetch_by_sha_prefix_path_and_into() {
    let f = build_fixture();
    adopt(&f);
    let sha = sha256(b"hello world\n");
    let o = libr(&f, &["--format", "json", "fetch", &sha[..10]]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(stdout(&o).contains("a.txt"));

    // Ambiguous fetch fails and lists candidates; --all allows it.
    let o = libr(&f, &["fetch", "collections"]);
    assert!(!o.status.success());
    let o = libr(&f, &["fetch", "collections", "--all"]);
    assert!(o.status.success());

    // --into copies out.
    let dest = f.library.parent().unwrap().join("out");
    let o = libr(&f, &["fetch", "b.json", "--into", dest.to_str().unwrap()]);
    assert!(o.status.success());
    assert_eq!(std::fs::read(dest.join("b.json")).unwrap(), br#"{"x":1}"#);
}

#[test]
fn deep_storage_index_fetch_and_cache() {
    let f = build_fixture();
    adopt(&f);
    // Unindexed: helpful failure.
    let o = libr(&f, &["fetch", "deep:deep1"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("index"));

    let o = libr(&f, &["adopt", "--index-archive", "deep.tar.gz"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(stdout(&o).contains("1 new members"));

    let o = libr(&f, &["--format", "json", "fetch", "deep:deep1"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    let path = v[0]["path"].as_str().unwrap().to_string();
    assert!(path.contains(".cache"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "buried treasure\n");

    // Second fetch serves from cache even if the archive disappears.
    std::fs::remove_file(f.library.parent().unwrap().join("deep.tar.gz")).unwrap();
    let o = libr(&f, &["fetch", "deep:deep1"]);
    assert!(o.status.success());
}

#[test]
fn verify_full_then_detect_tamper() {
    let f = build_fixture();
    adopt(&f);
    let o = libr(&f, &["verify", "--full"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(stdout(&o).contains("3/3 verified"));

    std::fs::write(f.library.join("collections/alpha/a.txt"), b"tampered!!!!").unwrap();
    let o = libr(&f, &["verify", "--full"]);
    assert!(!o.status.success());
    assert!(stdout(&o).contains("SIZE-MISMATCH") || stdout(&o).contains("HASH-MISMATCH"));
}

fn write_policy(f: &Fixture) {
    std::fs::write(
        f.library.join("policy.toml"),
        r#"[policy]
version = 1

[facets.system]
values = ["alpha-sys", "beta-sys"]
description = "which experimental program"

[facets.color]
description = "open facet"
"#,
    )
    .unwrap();
}

#[test]
fn facet_authority_import_and_filters() {
    let f = build_fixture();
    adopt(&f);

    // No policy: facet filters refuse politely.
    let o = libr(&f, &["inventory", "system=alpha-sys"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("policy.toml"));

    write_policy(&f);
    let o = libr(&f, &["--format", "json", "facets", "--keys"]);
    assert!(o.status.success());
    assert!(stdout(&o).contains("alpha-sys"));

    // Import: bad key and illegal value rejected; good import lands.
    let slip = f.library.parent().unwrap().join("facets.jsonl");
    std::fs::write(
        &slip,
        r#"{"path": "collections/alpha/net_model.pt", "facets": {"nope": "x"}}"#,
    )
    .unwrap();
    let o = libr(&f, &["facet-import", slip.to_str().unwrap()]);
    assert!(!o.status.success());

    std::fs::write(
        &slip,
        r#"{"path": "collections/alpha/net_model.pt", "facets": {"system": "gamma"}}"#,
    )
    .unwrap();
    let o = libr(&f, &["facet-import", slip.to_str().unwrap()]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("legal"));

    std::fs::write(
        &slip,
        concat!(
            r#"{"path": "collections/alpha/net_model.pt", "facets": {"system": "alpha-sys", "color": "indigo"}}"#,
            "\n",
            r#"{"path": "collections/beta/b.json", "facets": {"system": "beta-sys"}}"#,
        ),
    )
    .unwrap();
    let o = libr(&f, &["facet-import", slip.to_str().unwrap()]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(stdout(&o).contains("3 facet assignments"));

    // Facet filters: exact, fuzzy, combined with item keys.
    let o = libr(&f, &["--format", "json", "inventory", "system=alpha-sys"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1);
    assert!(v[0]["facets"].as_str().unwrap().contains("color=indigo"));

    let o = libr(
        &f,
        &[
            "--format",
            "json",
            "inventory",
            "color~=ndig",
            "kind=model-checkpoint",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1);

    // Illegal value in a filter is a vocabulary error, not an empty result.
    let o = libr(&f, &["inventory", "system=gamma"]);
    assert!(!o.status.success());

    // Fetch through facets.
    let o = libr(&f, &["--format", "json", "fetch", "system=beta-sys"]);
    assert!(o.status.success());
    assert!(stdout(&o).contains("b.json"));

    // Facet listing for a filtered subset.
    let o = libr(&f, &["--format", "json", "facets", "collection=alpha"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 2);
}

fn write_shelving_policy(f: &Fixture) {
    std::fs::write(
        f.library.join("policy.toml"),
        r#"[policy]
version = 1

[facets.system]
values = ["alpha-sys", "beta-sys"]

[facets.seed]

[[kinds]]
name = "model-checkpoint"
match = ["*_model.pt"]

[[kinds]]
name = "result-json"
match = ["*.json"]

[[kinds]]
name = "doc"
match = ["*.txt", "*.md"]

[profiles.training-run]
description = "a trained model with its results"
require_kinds = ["model-checkpoint", "result-json"]
require_facets = ["system", "seed"]
"#,
    )
    .unwrap();
}

#[test]
fn shelve_dedup_and_immutability() {
    let f = build_fixture();
    adopt(&f);
    write_shelving_policy(&f);
    let ext = f.library.parent().unwrap().join("incoming");
    std::fs::create_dir_all(&ext).unwrap();
    std::fs::write(ext.join("new_model.pt"), b"weights-1").unwrap();
    // Duplicate content of an already-shelved item under a new name:
    std::fs::write(ext.join("copy.json"), br#"{"x":1}"#).unwrap();

    let o = libr(
        &f,
        &["shelve", ext.to_str().unwrap(), "--collection", "alpha"],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(stdout(&o).contains("duplicate"));
    assert!(f.library.join("collections/alpha/new_model.pt").is_file());
    assert!(!f.library.join("collections/alpha/copy.json").exists());

    // Ledgered, catalog consistent, verify clean.
    let conn = rusqlite::Connection::open(f.library.join("catalog.db")).unwrap();
    let ledger: i64 = conn
        .query_row(
            "SELECT count(*) FROM dedup_ledger WHERE excluded LIKE '%copy.json'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(ledger, 1);
    drop(conn);
    let o = libr(&f, &["verify", "--full"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));

    // Immutability: same name, different content is refused.
    std::fs::write(ext.join("new_model.pt"), b"weights-CHANGED").unwrap();
    let o = libr(
        &f,
        &[
            "shelve",
            ext.join("new_model.pt").to_str().unwrap(),
            "--collection",
            "alpha",
        ],
    );
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("immutable"));
}

#[test]
fn shelve_quarantine_and_promote_roundtrip() {
    let f = build_fixture();
    adopt(&f);
    write_shelving_policy(&f);
    let ext = f.library.parent().unwrap().join("run-output");
    std::fs::create_dir_all(&ext).unwrap();
    std::fs::write(ext.join("final_model.pt"), b"trained-weights").unwrap();

    // Incomplete deposit (missing result-json + facets): quarantined, not refused.
    let o = libr(
        &f,
        &[
            "shelve",
            ext.join("final_model.pt").to_str().unwrap(),
            "--collection",
            "alpha",
            "--profile",
            "training-run",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("INCOMPLETE"));
    let o = libr(&f, &["--format", "json", "inventory", "collection=_intake"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1);
    assert!(v[0]["facets"]
        .as_str()
        .unwrap()
        .contains("status=incomplete"));

    // Summary nags.
    let o = libr(&f, &["summary"]);
    assert!(stdout(&o).contains("_intake"));

    // Fix the deposit: complete files + facets. Same content promotes out of intake.
    std::fs::write(ext.join("final_results.json"), br#"{"e": -1.0}"#).unwrap();
    let o = libr(
        &f,
        &[
            "shelve",
            ext.to_str().unwrap(),
            "--collection",
            "alpha",
            "--profile",
            "training-run",
            "--meta",
            "system=alpha-sys",
            "--meta",
            "seed=7",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(stdout(&o).contains("promote"));

    let o = libr(&f, &["--format", "json", "inventory", "collection=_intake"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(
        v.as_array().unwrap().len(),
        0,
        "intake should be empty after promotion"
    );

    let o = libr(
        &f,
        &[
            "--format",
            "json",
            "inventory",
            "collection=alpha",
            "seed=7",
        ],
    );
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 2);
    for item in v.as_array().unwrap() {
        assert!(!item["facets"].as_str().unwrap().contains("incomplete"));
    }
    let o = libr(&f, &["verify", "--full"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn shelve_strict_writes_nothing_and_staging_is_transient() {
    let f = build_fixture();
    adopt(&f);
    write_shelving_policy(&f);
    let ext = f.library.parent().unwrap().join("in2");
    std::fs::create_dir_all(&ext).unwrap();
    std::fs::write(ext.join("lonely_model.pt"), b"w").unwrap();

    let before: i64 = rusqlite::Connection::open(f.library.join("catalog.db"))
        .unwrap()
        .query_row("SELECT count(*) FROM items", [], |r| r.get(0))
        .unwrap();
    let o = libr(
        &f,
        &[
            "shelve",
            ext.join("lonely_model.pt").to_str().unwrap(),
            "--collection",
            "alpha",
            "--profile",
            "training-run",
            "--strict",
        ],
    );
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("nothing was written"));
    let after: i64 = rusqlite::Connection::open(f.library.join("catalog.db"))
        .unwrap()
        .query_row("SELECT count(*) FROM items", [], |r| r.get(0))
        .unwrap();
    assert_eq!(before, after);
    assert!(
        !f.library.join(".staging").exists()
            || std::fs::read_dir(f.library.join(".staging"))
                .unwrap()
                .next()
                .is_none()
    );

    // Dry run also writes nothing.
    let o = libr(
        &f,
        &[
            "shelve",
            ext.join("lonely_model.pt").to_str().unwrap(),
            "--collection",
            "alpha",
            "--dry-run",
        ],
    );
    assert!(o.status.success());
    assert!(!f.library.join("collections/alpha/lonely_model.pt").exists());

    // New collections require a description.
    let o = libr(
        &f,
        &[
            "shelve",
            ext.join("lonely_model.pt").to_str().unwrap(),
            "--collection",
            "gamma",
        ],
    );
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("--describe"));
    let o = libr(
        &f,
        &[
            "shelve",
            ext.join("lonely_model.pt").to_str().unwrap(),
            "--collection",
            "gamma",
            "--describe",
            "third shelf",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn slip_template_lists_requirements() {
    let f = build_fixture();
    adopt(&f);
    write_shelving_policy(&f);
    let o = libr(&f, &["slip", "training-run"]);
    assert!(o.status.success());
    let s = stdout(&o);
    assert!(s.contains("system = \"\""));
    assert!(s.contains("one of: alpha-sys, beta-sys"));
    assert!(s.contains("model-checkpoint, result-json"));
    let o = libr(&f, &["slip", "nope"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("available"));
}

#[test]
fn release_bundle_with_manifest() {
    let f = build_fixture();
    adopt(&f);
    let out = f.library.parent().unwrap().join("drop");

    // Empty filters need an explicit flag.
    let o = libr(&f, &["release", "--out", out.to_str().unwrap()]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("--everything"));

    let o = libr(
        &f,
        &[
            "release",
            "kind=model-checkpoint",
            "--out",
            out.to_str().unwrap(),
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(out.join("collections/alpha/net_model.pt").is_file());

    let manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(out.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["schema"], "libr-release-v1");
    assert_eq!(manifest["item_count"], 1);
    assert_eq!(
        manifest["items"][0]["sha256"],
        sha256(b"\x00\x01fakeweights")
    );

    // The loan is recorded.
    let n: i64 = rusqlite::Connection::open(f.library.join("catalog.db"))
        .unwrap()
        .query_row("SELECT count(*) FROM releases", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 1);

    // Releases never clobber a non-empty destination.
    let o = libr(&f, &["release", "kind=doc", "--out", out.to_str().unwrap()]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("clobber"));
}

#[test]
fn report_snapshot_and_search() {
    let f = build_fixture();
    adopt(&f);
    let out = f.library.parent().unwrap().join("snap.html");
    let o = libr(&f, &["report", "--out", out.to_str().unwrap()]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let html = std::fs::read_to_string(&out).unwrap();
    assert!(html.contains("first shelf"));
    assert!(html.contains("net_model.pt"));
    assert!(html.contains("Deep storage"));

    // FTS search finds by token; sync trigger covers newly shelved items.
    let o = libr(&f, &["--format", "json", "search", "net_model.pt"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1);

    write_shelving_policy(&f);
    let ext = f.library.parent().unwrap().join("searchable");
    std::fs::create_dir_all(&ext).unwrap();
    std::fs::write(ext.join("findme_model.pt"), b"searchable-weights").unwrap();
    let o = libr(
        &f,
        &[
            "shelve",
            ext.join("findme_model.pt").to_str().unwrap(),
            "--collection",
            "alpha",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let o = libr(&f, &["--format", "json", "search", "findme_model.pt"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1);
}
