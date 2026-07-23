# The catalog contract (schema v1)

`catalog.db` is a SQLite database at the library root and the single source
of truth. It is a **public contract**: consumers may read it directly with
SQL. The librarian is the only writer. `PRAGMA user_version` carries the
schema version; the binary applies additive migrations keyed on it.

## Core tables (pre-existing; adopted, not invented)

```sql
collections(name TEXT PRIMARY KEY, description TEXT)

items(path TEXT PRIMARY KEY,      -- library-root-relative shelf path
      collection TEXT,            -- FK collections.name; '_intake' = quarantine
      kind TEXT,                  -- vocabulary defined by library policy
      bytes INTEGER,
      sha256 TEXT,                -- lowercase hex; the integrity reference
      source TEXT)                -- provenance: archive, loose file, or origin path

dedup_ledger(excluded TEXT,       -- what was NOT shelved
             reason TEXT,
             canonical TEXT)      -- where the canonical copy lives

deep_storage(archive TEXT,        -- tarball filename in the library's parent dir
             member_pattern TEXT,
             contents TEXT,
             retrieval TEXT)      -- human retrieval command
```

## Librarian tables (created at adoption)

```sql
meta(key TEXT PRIMARY KEY, value TEXT)
-- keys: adopted_at, last_verified, last_verified_result, indexed:<archive>

deep_members(archive TEXT, member TEXT, PRIMARY KEY(archive, member))
-- one row per file inside an indexed deep-storage archive; what makes
-- deep storage fetchable by name (libr fetch deep:<substring>)
```

## Invariants

- Every `items` row corresponds to a file at `<library>/<path>` whose
  sha256 matches. `libr verify` audits this; disagreement is a finding,
  never auto-repaired.
- `items.path` is relative, `/`-separated, and never escapes the root.
- Deep-storage archives live in the library's **parent** directory.
- The librarian never parses names for meaning. (Meaning arrives with the
  facet system in schema v2.)

## v2: the facet system (current)

```sql
facets(path TEXT, key TEXT, value TEXT, PRIMARY KEY(path, key))
-- the subject index; keys/values validated against the library's
-- policy.toml authority at import time

collection_facets(collection TEXT, key TEXT, value TEXT,
                  PRIMARY KEY(collection, key))
-- default facets applied at shelve time (phase 3); queries read only
-- the materialized per-item facets table
```

Names are opaque addresses; **meaning lives in facets**. Filter grammar:
any non-item key in `libr inventory`/`fetch` filters resolves through the
facet table after authority validation.

## v3: lending + search (current)

```sql
releases(id INTEGER PRIMARY KEY, created_at TEXT, filters TEXT, out TEXT,
         items INTEGER, bytes INTEGER, manifest_sha256 TEXT)
-- one row per `libr release`; the manifest hash makes any released bundle
-- traceable back to exact catalog state

items_fts  -- FTS5 external-content index over items(path, source), kept
-- in sync by triggers; built once at adoption (meta key fts_built).
-- Absent on SQLite builds without FTS5; search falls back to LIKE.
```

Release manifests (`manifest.json`, schema `libr-release-v1`) carry per-item
path, collection, kind, bytes, sha256, and facets, plus the catalog
user_version and the filters that selected the set.
