mod adopt;
mod catalog;
mod facets;
mod fetch;
mod filters;
mod inventory;
mod out;
mod policy;
mod release;
mod report;
mod shelve;
mod verify;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

/// A process-opinionated, content-agnostic librarian.
///
/// The catalog is authoritative; the filesystem is the shelf; the librarian
/// is the transaction layer that keeps them coherent.
#[derive(Parser)]
#[command(name = "libr", version, about)]
struct Cli {
    /// Library root (defaults to $LIBR_LIBRARY, then ~/Documents/data_backups/library)
    #[arg(long, global = true)]
    library: Option<PathBuf>,

    /// Output format
    #[arg(long, global = true, default_value = "table", value_parser = ["table", "json", "csv"])]
    format: String,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List collections with their descriptions
    Collections,
    /// List items, optionally filtered (kind=x collection=y path~=z sha256=prefix source~=w)
    Inventory { filters: Vec<String> },
    /// Library overview: collections, sizes, intake, verification age
    Summary,
    /// Read-only SQL against the catalog
    Query { sql: String },
    /// Re-hash items against the catalog
    Verify {
        /// Verify a random sample of N items
        #[arg(long, conflicts_with = "full")]
        sample: Option<usize>,
        /// Verify every item
        #[arg(long)]
        full: bool,
    },
    /// Resolve an item to a path; extract deep-storage members on demand.
    ///
    /// TARGET is a catalog path, a sha256 prefix, filters (k=v ...), or
    /// `deep:<member-substring>` for deep-storage retrieval.
    Fetch {
        target: Vec<String>,
        /// Copy the item(s) into this directory instead of returning shelf paths
        #[arg(long)]
        into: Option<PathBuf>,
        /// Allow multiple matches
        #[arg(long)]
        all: bool,
    },
    /// Adopt a library: stamp the schema version, create librarian tables
    Adopt {
        /// Index a deep-storage archive's members into the catalog (repeatable)
        #[arg(long = "index-archive")]
        index_archive: Vec<String>,
    },
    /// Show facet assignments (optionally filtered) or the authority (--keys)
    Facets {
        /// Show the facet authority from policy.toml instead of assignments
        #[arg(long)]
        keys: bool,
        filters: Vec<String>,
    },
    /// Bulk-import facet assignments from a JSONL file, validated against policy
    FacetImport { file: PathBuf },
    /// Deposit files (or directories) into a collection.
    ///
    /// Hash-first: duplicates are ledgered, never copied twice. Deposits
    /// failing profile/kind validation land in the _intake quarantine
    /// unless --strict. Re-shelving quarantined content with corrected
    /// metadata promotes it.
    Shelve {
        paths: Vec<PathBuf>,
        /// Target collection
        #[arg(long)]
        collection: Option<String>,
        /// Create the collection if new, with this description
        #[arg(long)]
        describe: Option<String>,
        /// Validate the deposit against a policy profile
        #[arg(long)]
        profile: Option<String>,
        /// Facets for the deposited items (repeatable: --meta system=j1j2)
        #[arg(long)]
        meta: Vec<String>,
        /// Deposit slip (TOML: collection, profile, [facets])
        #[arg(long)]
        slip: Option<PathBuf>,
        /// Kind override for files no `[[kinds]]` rule classifies
        #[arg(long)]
        kind: Option<String>,
        /// Shelve under a subdirectory of the collection
        #[arg(long)]
        subdir: Option<String>,
        /// Refuse invalid deposits instead of quarantining them
        #[arg(long)]
        strict: bool,
        /// Show the plan without writing anything
        #[arg(long)]
        dry_run: bool,
    },
    /// Print a deposit-slip template for a profile ("list" to enumerate)
    Slip { profile: String },
    /// Assemble filtered items into an output directory with a hash manifest
    Release {
        filters: Vec<String>,
        /// Output directory (must be empty; releases never clobber)
        #[arg(long)]
        out: PathBuf,
        /// Explicitly allow releasing with no filters (the whole shelf)
        #[arg(long)]
        everything: bool,
    },
    /// Write a self-contained HTML reading-room snapshot
    Report {
        #[arg(long, default_value = "libr-report.html")]
        out: PathBuf,
    },
    /// Full-text search over item paths and provenance
    Search { terms: String },
}

fn library_root(cli: &Cli) -> PathBuf {
    if let Some(p) = &cli.library {
        return p.clone();
    }
    if let Ok(p) = std::env::var("LIBR_LIBRARY") {
        return PathBuf::from(p);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join("Documents/data_backups/library")
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let root = library_root(&cli);
    let fmt = out::Format::parse(&cli.format);

    match &cli.command {
        Command::Adopt { index_archive } => adopt::run(&root, index_archive),
        Command::Collections => inventory::collections(&root, fmt),
        Command::Inventory { filters } => inventory::inventory(&root, filters, fmt),
        Command::Summary => inventory::summary(&root, fmt),
        Command::Query { sql } => inventory::query(&root, sql, fmt),
        Command::Verify { sample, full } => verify::run(&root, *sample, *full, fmt),
        Command::Fetch { target, into, all } => {
            fetch::run(&root, target, into.as_deref(), *all, fmt)
        }
        Command::Facets { keys, filters } => facets::facets(&root, *keys, filters, fmt),
        Command::FacetImport { file } => facets::import(&root, file),
        Command::Shelve {
            paths,
            collection,
            describe,
            profile,
            meta,
            slip,
            kind,
            subdir,
            strict,
            dry_run,
        } => shelve::run(
            &root,
            paths,
            &shelve::Options {
                collection: collection.clone(),
                describe: describe.clone(),
                profile: profile.clone(),
                meta: meta.clone(),
                slip: slip.clone(),
                kind: kind.clone(),
                subdir: subdir.clone(),
                strict: *strict,
                dry_run: *dry_run,
            },
            fmt,
        ),
        Command::Slip { profile } => shelve::slip(&root, profile),
        Command::Release {
            filters,
            out,
            everything,
        } => release::run(&root, filters, out, *everything),
        Command::Report { out } => report::run(&root, out),
        Command::Search { terms } => inventory::search(&root, terms, fmt),
    }
}
