# Shelving: the producer's one-pager

You trained something, measured something, or wrote something. Here is how
it enters the library — from a workstation, a cluster job, or a Colab cell.

## The short version

```sh
libr slip training-run          # see what a complete deposit needs
libr shelve run_output/ \
    --collection j1j2-signstudy \
    --profile training-run \
    --meta system=j1j2 --meta arch=dpmixer --meta seed=3 \
    --meta phase=J2=0.5 --meta method=sign-study --meta lattice=4x4
```

Directories recurse. Add `--dry-run` first if unsure — it prints the full
plan (what shelves, what's a duplicate, where it lands) and writes nothing.

## What the librarian does with your deposit

1. **Hashes first.** Content already on a shelf is never copied twice —
   it's recorded in the dedup ledger with a pointer to the canonical copy.
2. **Classifies** every file against the library's `[[kinds]]` rules. A
   file no rule recognizes needs an explicit `--kind`.
3. **Validates** against the profile: required kinds present in the
   deposit, required facets provided. Facet values are checked against the
   library's authority (`libr facets --keys`).
4. **Lands atomically**: staged copy, hash re-verified, renamed into
   place; the catalog commits last, in one transaction.

## If your deposit is incomplete

It is **not refused** — it lands in the `_intake` quarantine, flagged
`status=incomplete`, and `libr summary` will nag about it. Nothing
incomplete reaches a proper collection; nothing offered is turned away.

To fix it: gather the missing pieces (the violation messages name them
exactly), then **re-shelve the same content with complete metadata** — the
librarian recognizes the hashes and *promotes* the quarantined items into
the target collection instead of duplicating them.

Prefer hard failure in CI? `--strict` refuses invalid deposits outright
and guarantees nothing was written.

## Slips: deposits as files

`libr slip <profile>` prints a TOML template. Fill it once, keep it next
to your experiment driver, and every deposit becomes:

```sh
libr shelve outputs/ --slip deposit.toml
```

Flags override slip values. New experiment series? A new collection is a
deliberate act: `--collection my-new-series --describe "what this shelf is"`.
