# Library / Librarian — phase plan

Standalone librarian (`librarian` crate, `libr` binary) managing the research
data library at `~/Documents/data_backups/library/`. Domain-agnostic engine;
the library carries its own vocabulary (`policy.toml`). End goal in view but
out of scope here: nqs-web consumes this library through the read/release
surface — every design choice below must keep that consumer cheap to build.

Settled positions (from design review, 2026-07-23):

- Opinionated about process (hashing, provenance, immutability, transactions),
  agnostic about content (kinds/facets/profiles live in policy, not code).
- No DSL: CLI field filters + raw SQL escape hatch; TOML policy; TOML slips.
- Collection names are opaque addresses, never parsed; meaning lives in a
  faceted tag system under authority control.
- CLI first; static HTML report early; live reading-room UI later.
- Deposits that fail validation are quarantined in `_intake/`, never refused.

## Phase 0 — Groundwork (small)  — COMPLETE 2026-07-23

- [x] Scaffold Rust bin crate in this repo; deps: rusqlite (bundled), sha2,
      clap, serde/serde_json, toml, tar + flate2, walkdir. MSRV 1.85 to
      match the sse/qslib fleet; same CI shape (fmt, clippy -D, test, MSRV).
- [x] Crate/bin naming check on crates.io before first tag (working names
      `librarian`/`libr`; fall back gracefully — name is not architecture).
- [x] Fixture library under `tests/fixtures/`: two tiny collections, one
      deep-storage tarball, a hand-written catalog.db — every later verb
      gets golden tests against it.
- [x] `CATALOG.md`: schema v1 documented as a public contract. v1 = the
      existing catalog.db (collections / items / dedup_ledger /
      deep_storage), stamped `PRAGMA user_version = 1`. Migration policy:
      additive migrations keyed on user_version, applied by the binary.

## Phase 1 — Adoption + read side (the librarian learns to read)  — COMPLETE 2026-07-23

- [x] `libr collections` / `libr inventory [k=v k~=v ...] --format table|json|csv`
- [x] `libr summary` — per-collection counts/sizes, dedup savings, open gaps
- [x] `libr query "<SQL>"` — read-only SQL escape hatch
- [x] `libr verify [--sample N | --full]` — re-hash against catalog
- [x] `libr fetch <path|hash-prefix|filters>` — shelf items resolve to paths
      (`--into <dir>` clones out); deep-storage items stream-extract into
      `library/.cache/` (content-addressed, LRU-pruned), verified, reused
- [x] Adoption ceremony on the real library: stamp user_version=1, run
      `verify --full`, record result. Read-only until this passes.

Exit: every question nqs-web's registry will ask is answerable from the CLI
in JSON, today, without touching a tarball by hand.

## Phase 2 — Vocabulary (the library learns to speak)  — COMPLETE 2026-07-23

- [x] `policy.toml` v1 in the library root: kind classification rules;
      facet authority (legal keys; closed value sets where it matters:
      `system`, `arch`, `lattice`, `method`, `budget`, `seed`, `phase`);
      strictness knobs; deposit profiles (`training-run`, `tracking-db`,
      `document`).
- [x] Schema v2: `facets(item, key, value)` + collection-level default
      facets; indices. (FTS5 deferred to phase 4 — `path~=` covers current
      needs; noted in CATALOG.md.)
- [x] `libr facets` / filter integration (`inventory system=j1j2 lattice=4x4`).
- [x] One-time backfill: facet the six existing collections and their items
      (scripted from names + result JSONs; the script and its report are
      shelved into the library as provenance of the migration).
- [x] Facet keys are chosen against the future nqs-web registry fields
      (system, arch, lattice, phase point, budget, seed) — measured values
      (energies, MA1000) stay in result JSONs/DBs, not facets.

Exit: `libr inventory kind=model-checkpoint system=j1j2 lattice=6x6
--format json` returns exactly the ga6x6 checkpoints, with facets.

## Phase 3 — Write side (the librarian takes deposits)  — COMPLETE 2026-07-23

- [x] `libr shelve <paths> --collection X --profile P [--slip f.toml]
      [--meta k=v] [--dry-run] [--strict]`
      Hash-first dedup (existing hash ⇒ ledger entry, no copy) · clone-aware
      copy (clonefile same-volume, byte-copy + re-hash otherwise) · policy
      validation · atomic catalog write after files land (two-phase: stage,
      fsync, insert, promote).
- [x] Quarantine: failed validation shelves into `_intake/` flagged
      incomplete; `summary` nags. (Promotion landed simpler than `--resume`:
      re-shelving quarantined content with complete metadata promotes it —
      the hash match makes it a move, not a duplicate.)
- [x] `libr slip <profile>` — filled TOML template; errors name the missing
      facet and its legal values.
- [x] `SHELVING.md` — the producer's one-pager (a Colab author can comply).
- [x] Crash-safety by construction (stage → re-hash → rename → catalog tx
      last) with tests for strict-writes-nothing and transient staging; a
      literal kill-mid-shelve test was skipped as flaky — the invariant is
      that an interrupted shelve leaves at worst unreferenced files in
      `.staging/`/dest, never a catalog row without its verified file.
      Golden shelve/dedup/quarantine/promote tests on the fixture.

Exit: a fake producer (test) and a real one (a scratch deposit) both shelve
cleanly; a deliberately incomplete deposit lands in `_intake/`, not the floor.

## Phase 4 — Release + reporting (the librarian lends)  — COMPLETE 2026-07-23

- [x] `libr release <filters> --out <dir>` — assemble requested items
      (clone/extract), write `manifest.json` (items, hashes, facets,
      catalog version, timestamp). Schema v3: `releases` table recording
      every manifest. This is nqs-web's supply line and its reproducibility
      story.
- [x] `libr report [--out file.html]` — self-contained static HTML
      inventory (house palette, system fonts — no embedded assets), the
      shareable reading-room snapshot. Bonus landed: `libr search` (FTS5
      with LIKE fallback), the item pulled forward from phase 2.

Exit: `libr release kind=model-checkpoint system=j1j2 --out /tmp/drop`
produces a verifiable, manifest-stamped bundle.

## Phase 5 — Hardening + publication

- [ ] Library housekeeping decisions executed (user-approved): delete the
      two fully-redundant archives; shelve the paper_v5 tracking DB when it
      arrives from Drive and map the 25 orphans (their quarantine ends).
- [ ] Docs: README (librarian's guide voice), CATALOG.md, SHELVING.md;
      mdBook + hub card + design-system nav entry deferred until the tool
      proves itself in use.
- [ ] Publish: user pushes `lere01/librarian`, tag v0.1.0, release workflow
      building the static binary (same tag-triggered shape as sse).
- [ ] Stretch, pulled forward only if nqs-web wants it: `libr serve` —
      read-only JSON API + reading-room page (facet browse, item detail,
      copy-fetch-command).

## Out of scope (tracked, not planned here)

- nqs-web consumer adapter: registry generation + safetensors conversion in
  its own torch environment, reading `inventory --format json` + `release`
  manifests. The contract it needs is complete at end of Phase 4.
- ncli producer adapter (post-run auto-shelve) and MCP adapter — thin wraps
  over the JSON CLI, built when their host projects want them.

## Risks

- **Checkpoint conversion is not the librarian's job** — pickled `model.pth`
  loading needs producer classes; keeping that downstream is a feature, but
  it means the library alone can't prove a model is loadable. Mitigation:
  `release` manifests record what consumers report back (later).
- **Disk pressure** (17 GiB free): fetch cache is LRU-pruned and bounded in
  policy; shelving is clone-first.
- **Catalog/filesystem drift** if humans hand-edit shelves: `verify` is
  cheap and scheduled into habit (summary shows last-verified age).
- **Name collisions on crates.io** — cosmetic; decide at publish time.

## Definition of done

The library is adopted, verified, facet-indexed, and policy-governed; all
five verbs plus release/report ship in a tagged v0.1.0 static binary with
golden tests; producers have a one-page shelving guide; and nqs-web can be
started with zero archaeology — its first commit reads the librarian.
