# librarian

A process-opinionated, content-agnostic librarian for research data
libraries. One static binary, `libr`. The catalog is authoritative; the
filesystem is the shelf; the librarian is the transaction layer that keeps
them coherent.

Opinionated about **process**: every item hashed, provenance required,
shelf copies immutable, catalog and filesystem move together. Agnostic
about **content**: kinds, facets, and deposit profiles are policy carried
by the library itself, not this tool.

## Verbs (phase 1 — the read side)

```sh
libr collections                       # shelves and their sizes
libr inventory kind=model-checkpoint   # filter: k=v exact, k~=v substring
libr inventory path~=6x6 --format json # every verb speaks table|json|csv
libr summary                           # overview, intake nags, verify age
libr query "SELECT ... "               # read-only SQL escape hatch
libr verify --sample 50                # re-hash against the catalog
libr verify --full                     # ... everything, stamps the result
libr fetch <path|sha-prefix|filters>   # resolve to a real path
libr fetch deep:<member-substring>     # extract from deep storage, cached
libr fetch b.json --into /tmp/work     # copy out (APFS clone when possible)
libr adopt [--index-archive x.tar.gz]  # take responsibility for a catalog
```

## Facets (phase 2 — the subject index)

Collection and file names are opaque addresses; meaning lives in facets,
validated against the library's own `policy.toml` authority:

```sh
libr facets --keys                                    # the authority
libr inventory kind=model-checkpoint system=j1j2 lattice=6x6
libr fetch arch=dpmixer phase=J2=0.5 gauge=gauge --all
libr facet-import assignments.jsonl                   # bulk load, validated
```

## Shelving (phase 3 — the write side)

Hash-first dedup, policy-classified kinds, profile validation, atomic
two-phase landing, and an `_intake` quarantine for incomplete deposits —
see `SHELVING.md` for the producer's guide:

```sh
libr slip training-run                 # what a complete deposit needs
libr shelve outputs/ --collection X --profile training-run \
    --meta system=j1j2 --meta arch=dpmixer --meta seed=3
libr shelve outputs/ --slip deposit.toml --dry-run
```

## Lending (phase 4 — release, report, search)

```sh
libr release kind=model-checkpoint system=j1j2 --out /tmp/drop
    # assembles the set + manifest.json (hashes, facets, catalog version);
    # the loan is recorded in the releases table. Never clobbers.
libr report --out snapshot.html        # self-contained reading-room page
libr search "ga6x6 dpmixer model.pt"   # FTS5 (LIKE fallback); prefix* works
```

The library root comes from `--library`, then `$LIBR_LIBRARY`, then the
default. See `CATALOG.md` for the schema contract and `PLAN.md` for the
roadmap (policy + facets, shelving, release manifests).

## Build

```sh
cargo build --release   # single binary: target/release/libr
cargo test              # golden tests against a synthetic fixture library
```
