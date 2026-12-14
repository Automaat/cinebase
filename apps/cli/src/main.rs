mod review;

use anyhow::{Context, Result};
use cinebase_catalog::{Catalog, inventory, scan};
use clap::{Parser, Subcommand, ValueEnum};
use serde::Serialize;
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about = "Local photo and video catalog. JSON on stdout.")]
struct Cli {
    /// Local SQLite path, outside your media folder
    #[arg(long, env = "CINEBASE_DB", default_value = "cinebase.sqlite")]
    db: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Add files from a local or mounted directory
    Scan { collection: String, root: PathBuf },
    /// Add an offline GNU find inventory from stdin (size NUL relative_path NUL)
    Import { collection: String },
    /// Count photos, videos and total bytes
    Stats {
        #[arg(long)]
        collection: Option<String>,
    },
    /// Search collection names, paths and tags by word prefix
    Search {
        #[arg(default_value = "")]
        query: String,
        #[arg(long)]
        collection: Option<String>,
        #[arg(long, value_enum)]
        kind: Option<Kind>,
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
    /// Replace the local tags for one asset. Pass an empty string to clear
    Tag { id: i64, tags: String },
    /// Write a self-contained HTML contact sheet, in selection order
    Review {
        collection: String,
        root: PathBuf,
        output: PathBuf,
        #[arg(required=true,num_args=1..=100)]
        ids: Vec<i64>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Kind {
    Photo,
    Video,
}

fn print_json(value: impl Serialize) -> Result<()> {
    serde_json::to_writer_pretty(std::io::stdout().lock(), &value)?;
    println!();
    Ok(())
}

fn main() -> Result<()> {
    let args = Cli::parse();
    let mut db = Catalog::open(&args.db).context("open local catalog")?;
    match args.command {
        Command::Scan { collection, root } => print_json(db.import(&collection, &scan(&root)?)?),
        Command::Import { collection } => {
            print_json(db.import(&collection, &inventory(std::io::stdin().lock())?)?)
        }
        Command::Stats { collection } => print_json(db.counts(collection.as_deref())?),
        Command::Search {
            query,
            collection,
            kind,
            limit,
        } => {
            let kind = kind.map(|k| match k {
                Kind::Photo => "photo",
                Kind::Video => "video",
            });
            print_json(db.search(&query, collection.as_deref(), kind, limit)?)
        }
        Command::Tag { id, tags } => {
            db.tag(id, &tags)?;
            print_json(db.get(id)?)
        }
        Command::Review {
            collection,
            root,
            output,
            ids,
        } => {
            let report = review::write(&db, &collection, &root, &output, &ids)?;
            print_json(report)
        }
    }
}
