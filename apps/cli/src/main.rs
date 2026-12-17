mod analyze;
mod cache;
mod captions;
mod culling;
mod direct;
mod edit;
mod enrich;
mod finishing;
mod framing;
mod lightroom;
mod mcp;
mod propose;
mod remotion;
mod render;
mod resolve;
mod review;
mod revision;
mod sound;
mod studio;
mod study;
mod timeline;
mod timing;
mod titles;
mod typography;
mod vision;
mod visuals;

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
    /// Back up a local Studio catalog and optional project cache
    Backup(studio::backup::Create),
    /// Verify and recover a backup into a new directory
    Restore {
        archive: PathBuf,
        destination: PathBuf,
    },
    /// Add files from a local or mounted directory
    Scan {
        collection: String,
        root: PathBuf,
        #[arg(long)]
        probe: bool,
    },
    /// Transcribe indexed videos locally, skipping existing speech
    Transcribe(enrich::Transcribe),
    /// Read cached recording quality or refresh it from the collection root
    AudioQuality {
        id: i64,
        #[arg(long)]
        root: Option<PathBuf>,
    },
    /// Assign travel scene suggestions and relative thumbnail quality
    Classify { model: PathBuf },
    /// Suggest wildlife and broad place labels from a trip's local SigLIP index
    SuggestLabels { trip: i64, model: PathBuf },
    /// Assemble a versioned plan from a board or ordered queries
    Draft(edit::Draft),
    /// Measure motion, exposure and texture on cached video at four samples per second
    Study(study::Study),
    /// Refresh trip video recommendations and optionally compare close takes locally
    Cull(culling::Options),
    /// Index visual descriptions of local proxies for Studio
    Visuals(visuals::Options),
    /// Cache subject positions for automatic portrait framing
    #[cfg(feature = "vision")]
    Track(visuals::Options),
    /// Turn a story brief into a scored, frame-accurate edit
    Direct(direct::Direct),
    /// Propose a story brief from timed speech within a duration budget
    Propose(propose::Propose),
    /// Smooth local tracking samples into a new plan for portrait framing
    Reframe(framing::Reframe),
    /// Render two previews and editable timelines offline
    Render {
        #[command(flatten)]
        options: render::Render,
        /// Local Remotion design JSON for a separate, transparent layer
        #[arg(long)]
        remotion: Option<std::path::PathBuf>,
    },
    /// Print a private version-2 edit plan from a Studio revision or rendered cut
    EditPlan(studio::EditPlan),
    /// Export a private, source-linked Resolve handoff from a rendered cut
    Resolve(resolve::Export),
    /// Print edited speech cues, or burn them into a new vertical copy with --font
    Captions(captions::Captions),
    /// Inspect timed speech and scene suggestions
    Insights { id: i64 },
    /// Inspect all variants and sidecars of a capture
    Variants { id: i64 },
    /// Use a specific variant, e.g. an edited JPEG. Omit the path to reset
    Prefer { id: i64, path: Option<String> },
    /// Queue a staged directory and JSON array of path, bytes and SHA-256 records
    Enqueue {
        collection: String,
        root: PathBuf,
        manifest: PathBuf,
    },
    /// Verify or retry a queued transfer and publish it atomically
    Work { id: i64 },
    /// Show persistent transfer state
    Job { id: i64 },
    /// Generate offline previews and searchable moments for one capture
    Analyze {
        root: PathBuf,
        #[arg(required=true,num_args=1..)]
        ids: Vec<i64>,
        #[arg(long)]
        proxy: bool,
        #[arg(long)]
        transcript: Option<PathBuf>,
        #[arg(long)]
        model: Option<PathBuf>,
    },
    /// Search indexed moments by transcript, labels, tags and optional visual semantics
    Moments {
        query: String,
        #[arg(long)]
        model: Option<PathBuf>,
        #[arg(long)]
        approximate: bool,
        #[arg(long)]
        collection: Option<String>,
        #[arg(long, default_value_t = 10)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        offset: usize,
    },
    /// Review cached photo and video moments without mounting the source drive
    Selects {
        output: PathBuf,
        #[arg(required=true,num_args=1..=100)]
        moment_ids: Vec<i64>,
    },
    /// Index only finished Lightroom JPEG exports and refresh changed files
    Lightroom {
        collection: String,
        root: PathBuf,
        #[arg(long)]
        model: Option<PathBuf>,
    },
    /// Generate private browser proxies and posters for an indexed collection
    WebCache {
        collection: String,
        root: PathBuf,
        output: PathBuf,
    },
    /// Run the private web library and optional Lightroom watcher
    Studio(studio::Options),
    /// Serve read-only search over MCP stdio
    Mcp {
        #[arg(long)]
        model: Option<PathBuf>,
    },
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
    if let Command::Backup(options) = args.command {
        return print_json(options.run(&args.db)?);
    }
    if let Command::Restore {
        archive,
        destination,
    } = args.command
    {
        studio::backup::restore(&archive, &destination)?;
        return print_json(destination);
    }
    if let Command::Mcp { model } = args.command {
        return mcp::serve(&args.db, model.as_deref());
    }
    if let Command::Studio(options) = args.command {
        return studio::serve(args.db, options);
    }
    if let Command::Resolve(options) = args.command {
        return print_json(options.run(&Catalog::read_view(&args.db)?)?);
    }
    if let Command::EditPlan(options) = args.command {
        return print_json(options.run(&Catalog::read_view(&args.db)?)?);
    }
    let mut db = Catalog::open(&args.db).context("open local catalog")?;
    match args.command {
        Command::Scan {
            collection,
            root,
            probe,
        } => {
            let mut entries = scan(&root)?;
            if probe {
                cinebase_catalog::probe_entries(&root, &mut entries)?;
            }
            db.prepare_audio(&root, &mut entries)?;
            print_json(db.import(&collection, &entries)?)
        }
        Command::AudioQuality { id, root } => match root {
            Some(root) => print_json(db.analyze_audio(&root, id)?),
            None => print_json(db.audio_quality(id)?),
        },
        Command::Transcribe(o) => print_json(enrich::transcribe(&mut db, o)?),
        Command::Classify { model } => print_json(enrich::classify(&mut db, &model)?),
        Command::SuggestLabels { trip, model } => {
            let mut encoder = vision::Encoder::new(Some(&model), false)?;
            print_json(db.suggest_labels(trip, vision::MODEL, |prompt| {
                encoder.text(prompt)?.context("missing model")
            })?)
        }
        Command::Reframe(o) => print_json(framing::reframe(&db, o)?),
        Command::Propose(o) => print_json(propose::propose(&db, o)?),
        Command::Direct(o) => print_json(direct::direct(&db, o)?),
        #[cfg(feature = "vision")]
        Command::Track(o) => print_json(visuals::tracking::index(&db, o)?),
        Command::Visuals(o) => print_json(visuals::index(&db, o)?),
        Command::Cull(o) => print_json(culling::run(&mut db, o)?),
        Command::Study(o) => print_json(study::study(&db, o)?),
        Command::Draft(o) => print_json(edit::draft(&db, o)?),
        Command::Captions(o) => print_json(o.run(&db)?),
        Command::Render { options, remotion } => {
            let result = if let Some(path) = remotion {
                options.render_with_overlay(&db, &path)?
            } else {
                options.render(&db)?
            };
            print_json(result)
        }
        Command::Insights { id } => {
            print_json(serde_json::json!({"speech":db.speech(id)?,"scenes":db.scenes(id)?}))
        }
        Command::Prefer { id, path } => {
            db.prefer(id, path.as_deref())?;
            print_json(db.get(id)?)
        }
        Command::Variants { id } => print_json(db.variants(id)?),
        Command::Enqueue {
            collection,
            root,
            manifest,
        } => {
            let files: Vec<cinebase_catalog::ManifestFile> =
                serde_json::from_slice(&std::fs::read(manifest)?)?;
            print_json(db.enqueue(&collection, &root, &files)?)
        }
        Command::Job { id } => print_json(db.job(id)?),
        Command::Work { id } => print_json(db.work(id)?),
        Command::Analyze {
            root,
            ids,
            proxy,
            transcript,
            model,
        } => print_json(analyze::index(
            &mut db,
            &root,
            &ids,
            proxy,
            transcript.as_deref(),
            model.as_deref(),
        )?),
        Command::Moments {
            query,
            model,
            approximate,
            collection,
            limit,
            offset,
        } => {
            let mut encoder = vision::Encoder::new(model.as_deref(), false)?;
            let vector = encoder.text(&query)?;
            print_json(db.moments(&cinebase_catalog::Query {
                text: &query,
                collection: collection.as_deref(),
                embedding: vector.as_deref().map(|v| (vision::MODEL, v)),
                ranking: if approximate {
                    cinebase_catalog::Ranking::Approximate
                } else {
                    cinebase_catalog::Ranking::Exact
                },
                limit,
                offset,
            })?)
        }
        Command::Selects { output, moment_ids } => {
            print_json(review::selects(&db, &output, &moment_ids)?)
        }
        Command::WebCache {
            collection,
            root,
            output,
        } => print_json(cache::build(&db, &collection, &root, &output)?),
        Command::Lightroom {
            collection,
            root,
            model,
        } => print_json(lightroom::sync(
            &mut db,
            &collection,
            &root,
            model.as_deref(),
            &mut lightroom::Seen::default(),
        )?),
        Command::Resolve(_)
        | Command::EditPlan(_)
        | Command::Studio(_)
        | Command::Mcp { .. }
        | Command::Backup(_)
        | Command::Restore { .. } => {
            unreachable!()
        }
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
