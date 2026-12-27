mod mcp;

use std::fs;
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::ExitCode;

use axiomem_bench::{
    compare_with_baseline, fact_graph, render_report, run_all_benchmarks, BenchmarkReport,
};
use axiomem_core::demo::{release_scenario, research_scenario, workflow_scenario};
use axiomem_core::{create_configured_store, InitConfig, TeamStore, TraceFormat};
use axiomem_retrieval::{EmbedderMode, RenderStyle};
use axiomem_sdk::{AuditOptions, AxiomemClient, SearchOptions};
use clap::{Args, Parser, Subcommand, ValueEnum};
use serde_json::{json, Value};

#[derive(Debug, Parser)]
#[command(
    name = "axiomem",
    version,
    about = "Axiomem (矩刻) — Ontology-based accountable memory & causal provenance for multi-agent collaboration"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Initialize a new local append-only SQLite memory store.
    Init {
        /// Path to the new SQLite database file (must be empty/non-existent).
        db: PathBuf,
        /// JSON configuration ({title, roster, policies?, delegations?, fact_schema?}).
        config: PathBuf,
        /// Fail unless the configuration explicitly enables human principals.
        #[arg(long)]
        require_team: bool,
    },
    /// Insert new accountable memory (plan, checkpoint, submit, attest, cite, review).
    Insert {
        db: PathBuf,
        actor: String,
        event_id: String,
        expected: usize,
        op: String,
        /// JSON object string, or '-' to read from stdin.
        data: String,
    },
    /// Update task ownership, handoff lifecycle, or scoped adoption (assign, takeover, offer, accept, cancel, adopt).
    Update {
        db: PathBuf,
        actor: String,
        event_id: String,
        expected: usize,
        op: String,
        /// JSON object string, or '-' to read from stdin.
        data: String,
    },
    /// Amend or retract prior memory without erasing history (amend_attest, withdraw, revoke, retire, reopen).
    Amend {
        db: PathBuf,
        actor: String,
        event_id: String,
        expected: usize,
        op: String,
        /// JSON object string, or '-' to read from stdin.
        data: String,
    },
    /// Low-level unified write accepting any valid Axiomem operation.
    Write {
        db: PathBuf,
        actor: String,
        event_id: String,
        expected: usize,
        op: String,
        /// JSON object string, or '-' to read from stdin.
        data: String,
    },
    /// Query projected memory views as JSON.
    Query {
        db: PathBuf,
        actor: String,
        #[arg(value_enum)]
        kind: QueryKind,
        /// Audit words / id:EVENT / [#SEQ] / related:EVENT / fact:FIELD[=JSON], sync cursor, or task/query/record ID.
        target: Option<String>,
        /// Filter audit by original event author.
        #[arg(long)]
        author: Option<String>,
        /// Filter audit by the responsible human, including their agents (format 3).
        #[arg(long)]
        principal: Option<String>,
        /// Filter audit by stored operation (for example, attest or withdraw).
        #[arg(long)]
        operation: Option<String>,
        #[arg(long)]
        at: Option<usize>,
        #[arg(long)]
        known: Option<usize>,
        #[arg(long, default_value_t = 0)]
        after: usize,
        #[arg(long, default_value_t = 30)]
        limit: usize,
        /// Return the compact causal projection when querying `resume` (~10x fewer tokens).
        #[arg(long)]
        brief: bool,
        #[command(flatten)]
        search: SearchArgs,
        /// Serialize JSON output on a single line without pretty-printing whitespace.
        #[arg(long)]
        compact: bool,
    },
    /// Search active memory using zero-LLM two-stage hierarchical retrieval (xMemory).
    Search {
        db: PathBuf,
        actor: String,
        /// Search words, or use an exact active citation such as 'id:fix' or '[#17]'.
        query: String,
        #[command(flatten)]
        search: SearchArgs,
        #[arg(long)]
        at: Option<usize>,
        #[arg(long)]
        known: Option<usize>,
        /// Serialize JSON output on a single line without pretty-printing whitespace.
        #[arg(long)]
        compact: bool,
    },
    /// Inspect the human-readable causal event timeline and Maker's Mark provenance tree.
    Trace {
        db: PathBuf,
        #[arg(long)]
        actor: Option<String>,
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        record: Option<String>,
        #[arg(long)]
        at: Option<usize>,
        #[arg(long)]
        known: Option<usize>,
        #[arg(long, value_enum, default_value_t = TraceOutput::Full)]
        format: TraceOutput,
    },
    /// Verify SQLite append-only triggers, ontology fingerprint, and SHA-256 hash chain.
    Verify {
        db: PathBuf,
        /// Require continuity with a trusted sync cursor, including its sequence.
        #[arg(long)]
        anchor: Option<String>,
        /// Revalidate every event under the rules in force at its prefix (slower).
        #[arg(long)]
        replay: bool,
        /// ID of the checkpoint or submission to compare byte for byte.
        #[arg(long, requires = "file")]
        record: Option<String>,
        /// Local artifact, or '-' for stdin. A final newline is significant.
        #[arg(long, requires = "record")]
        file: Option<PathBuf>,
    },
    /// Generate a self-contained synthetic scenario database for quickstart and testing.
    Demo {
        db: PathBuf,
        #[arg(long, value_enum, default_value_t = DemoScenario::Research)]
        scenario: DemoScenario,
        #[arg(long)]
        stop: Option<usize>,
    },
    /// Run a host-bound stdio MCP (Model Context Protocol) server for a single actor.
    Mcp {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        actor: String,
        /// Offer only the query tool and open SQLite read-only.
        #[arg(long)]
        read_only: bool,
        /// Existing host directory for a new metadata-only JSONL log per process.
        #[arg(long)]
        call_log_dir: Option<PathBuf>,
    },
    /// Run the multi-track open-source benchmark suite and compare against a saved baseline.
    Bench {
        /// Directory containing MANIFEST.json and pinned benchmark datasets.
        #[arg(long, default_value = "benchmarks/datasets")]
        datasets: PathBuf,
        /// Baseline scorecard JSON file used for regression diffing.
        #[arg(long, default_value = "benchmarks/baseline.json")]
        baseline: PathBuf,
        /// Optional path to write the full JSON benchmark report.
        #[arg(long)]
        output: Option<PathBuf>,
        /// Overwrite the baseline file with the current benchmark report.
        #[arg(long)]
        update_baseline: bool,
        /// Exit non-zero if any Hard Safety Gate > 0 or any metric regresses vs baseline.
        #[arg(long)]
        fail_on_regression: bool,
        /// Output rendering mode.
        #[arg(long, value_enum, default_value_t = BenchOutput::Table)]
        format: BenchOutput,
    },
    /// Run stratified Datalog supersession and bounded multi-hop retrieval on a fact-graph JSON file.
    QueryFacts {
        /// Path to a JSON request file ({facts: [[seq, rel, subj, obj], ...], queries: [...]}).
        input: PathBuf,
    },
}

#[derive(Debug, Args)]
struct SearchArgs {
    /// Limit search to this task and usable inputs, or filter audit by task.
    #[arg(long)]
    task: Option<String>,
    /// Estimated token limit for rendered search evidence, excluding JSON metadata and the handoff.
    #[arg(long, default_value_t = 250)]
    budget: usize,
    /// Search embedding backend.
    #[arg(long, value_enum, default_value_t = EmbedderArg::Tfidf)]
    embedder: EmbedderArg,
    /// Render extra provenance in search results.
    #[arg(long)]
    verbose_context: bool,
}

impl SearchArgs {
    fn options(&self, at: Option<usize>, known: Option<usize>) -> SearchOptions<'_> {
        SearchOptions {
            task: self.task.as_deref(),
            at,
            known,
            budget: Some(self.budget),
            embedder: self.embedder.into_mode(),
            render_style: if self.verbose_context {
                RenderStyle::Verbose
            } else {
                RenderStyle::Compact
            },
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum BenchOutput {
    Table,
    Json,
}

#[derive(Debug, Clone, Copy, Default, ValueEnum)]
enum EmbedderArg {
    #[default]
    Tfidf,
    Dense,
    Hybrid,
}

impl EmbedderArg {
    fn into_mode(self) -> EmbedderMode {
        match self {
            EmbedderArg::Tfidf => EmbedderMode::TfIdf,
            EmbedderArg::Dense => EmbedderMode::Dense,
            EmbedderArg::Hybrid => EmbedderMode::Hybrid,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum QueryKind {
    Contract,
    Board,
    Resume,
    ResumeBrief,
    Record,
    History,
    Trace,
    Search,
    /// Search verified history, including retracted or superseded statements.
    Audit,
    /// Start a snapshot or pass its returned cursor to catch up on team changes.
    Sync,
}

impl QueryKind {
    fn as_str(self) -> &'static str {
        match self {
            QueryKind::Contract => "contract",
            QueryKind::Board => "board",
            QueryKind::Resume => "resume",
            QueryKind::ResumeBrief => "resume_brief",
            QueryKind::Record => "record",
            QueryKind::History => "history",
            QueryKind::Trace => "trace",
            QueryKind::Audit => "audit",
            QueryKind::Sync => "sync",
            QueryKind::Search => "search",
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum TraceOutput {
    Full,
    Timeline,
    Tree,
    Json,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum DemoScenario {
    Workflow,
    Release,
    Research,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(outcome) => {
            if let Some(output) = outcome.stdout {
                println!("{output}");
            }
            ExitCode::from(outcome.exit_code)
        }
        Err(err) => {
            eprintln!("{}", json!({ "error": err }));
            ExitCode::from(2)
        }
    }
}

struct RunOutcome {
    stdout: Option<String>,
    exit_code: u8,
}

impl RunOutcome {
    fn ok(stdout: String) -> Self {
        Self {
            stdout: Some(stdout),
            exit_code: 0,
        }
    }
    fn empty() -> Self {
        Self {
            stdout: None,
            exit_code: 0,
        }
    }
}

fn run(cli: Cli) -> Result<RunOutcome, String> {
    match cli.command {
        Commands::Init {
            db,
            config,
            require_team,
        } => {
            let raw =
                fs::read_to_string(&config).map_err(|e| format!("failed to read config: {e}"))?;
            let cfg: InitConfig = axiomem_core::parse_unique_json(&raw)
                .and_then(serde_json::from_value)
                .map_err(|e| format!("invalid config JSON: {e}"))?;
            if require_team && cfg.delegations.is_none() {
                return Err("--require-team needs an explicit delegations map".into());
            }
            create_configured_store(&db, cfg).map_err(|e| e.to_string())?;
            Ok(RunOutcome::ok(pretty(&json!({
                "created": db,
                "head": 0,
            }))))
        }
        Commands::Insert {
            db,
            actor,
            event_id,
            expected,
            op,
            data,
        } => {
            let payload = parse_payload(&data)?;
            let mut session = AxiomemClient::new(&db)
                .session(&actor)
                .map_err(|e| e.to_string())?;
            let res = session
                .dispatch_tool_call(
                    "axiomem_insert",
                    json!({
                        "event_id": event_id,
                        "expected": expected,
                        "operation": op,
                        "data": payload,
                    }),
                )
                .map_err(|e| e.to_string())?;
            Ok(RunOutcome::ok(pretty(&res)))
        }
        Commands::Update {
            db,
            actor,
            event_id,
            expected,
            op,
            data,
        } => {
            let payload = parse_payload(&data)?;
            let mut session = AxiomemClient::new(&db)
                .session(&actor)
                .map_err(|e| e.to_string())?;
            let res = session
                .dispatch_tool_call(
                    "axiomem_update",
                    json!({
                        "event_id": event_id,
                        "expected": expected,
                        "operation": op,
                        "data": payload,
                    }),
                )
                .map_err(|e| e.to_string())?;
            Ok(RunOutcome::ok(pretty(&res)))
        }
        Commands::Amend {
            db,
            actor,
            event_id,
            expected,
            op,
            data,
        } => {
            let payload = parse_payload(&data)?;
            let mut session = AxiomemClient::new(&db)
                .session(&actor)
                .map_err(|e| e.to_string())?;
            let mapped = if op == "attest" {
                "amend_attest"
            } else {
                op.as_str()
            };
            let res = session
                .dispatch_tool_call(
                    "axiomem_amend",
                    json!({
                        "event_id": event_id,
                        "expected": expected,
                        "operation": mapped,
                        "data": payload,
                    }),
                )
                .map_err(|e| e.to_string())?;
            Ok(RunOutcome::ok(pretty(&res)))
        }
        Commands::Write {
            db,
            actor,
            event_id,
            expected,
            op,
            data,
        } => {
            let payload = parse_payload(&data)?;
            let mut session = AxiomemClient::new(&db)
                .session(&actor)
                .map_err(|e| e.to_string())?;
            let receipt = session
                .write_raw(&event_id, expected, &op, payload)
                .map_err(|e| e.to_string())?;
            Ok(RunOutcome::ok(pretty(
                &serde_json::to_value(receipt).unwrap(),
            )))
        }
        Commands::Query {
            db,
            actor,
            kind,
            target,
            author,
            principal,
            operation,
            at,
            known,
            after,
            limit,
            brief,
            search,
            compact,
        } => {
            let session = AxiomemClient::new(&db)
                .session(&actor)
                .map_err(|e| e.to_string())?;
            let kind_str = if brief && matches!(kind, QueryKind::Resume) {
                "resume_brief"
            } else {
                kind.as_str()
            };
            if !matches!(kind, QueryKind::Audit)
                && (author.is_some() || principal.is_some() || operation.is_some())
            {
                return Err("--author, --principal and --operation require audit".into());
            }
            let val = if matches!(kind, QueryKind::Audit) {
                session
                    .audit(
                        target.as_deref(),
                        AuditOptions {
                            task: search.task.as_deref(),
                            author: author.as_deref(),
                            principal: principal.as_deref(),
                            operation: operation.as_deref(),
                            at,
                            known,
                            after,
                            limit,
                        },
                    )
                    .map_err(|e| e.to_string())?
            } else if matches!(kind, QueryKind::Search) {
                let q = target
                    .as_deref()
                    .ok_or_else(|| "missing search query target for kind='search'".to_string())?;
                session
                    .search_context(q, search.options(at, known))
                    .map_err(|e| e.to_string())?
            } else {
                if search.task.is_some() {
                    return Err("--task is only supported for search and audit".into());
                }
                session
                    .query(kind_str, target.as_deref(), at, known, after, limit)
                    .map_err(|e| e.to_string())?
            };
            let out =
                if brief || compact || matches!(kind, QueryKind::ResumeBrief | QueryKind::Search) {
                    serde_json::to_string(&val).unwrap_or_else(|_| val.to_string())
                } else {
                    pretty(&val)
                };
            Ok(RunOutcome::ok(out))
        }
        Commands::Search {
            db,
            actor,
            query,
            search,
            at,
            known,
            compact,
        } => {
            let session = AxiomemClient::new(&db)
                .session(&actor)
                .map_err(|e| e.to_string())?;
            let val = session
                .search_context(&query, search.options(at, known))
                .map_err(|e| e.to_string())?;
            let out = if compact {
                serde_json::to_string(&val).unwrap_or_else(|_| val.to_string())
            } else {
                pretty(&val)
            };
            Ok(RunOutcome::ok(out))
        }
        Commands::Trace {
            db,
            actor,
            task,
            record,
            at,
            known,
            format,
        } => {
            if let Some(a) = actor {
                // Validate actor membership when explicitly specified.
                let _ = TeamStore::open(&db, &a).map_err(|e| e.to_string())?;
            }
            let report =
                TeamStore::inspect_trace(&db, task.as_deref(), record.as_deref(), at, known)
                    .map_err(|e| e.to_string())?;
            let rendered = match format {
                TraceOutput::Json => pretty(&serde_json::to_value(report).unwrap()),
                TraceOutput::Full => report.render_pretty(TraceFormat::Full),
                TraceOutput::Timeline => report.render_pretty(TraceFormat::Timeline),
                TraceOutput::Tree => report.render_pretty(TraceFormat::Tree),
            };
            Ok(RunOutcome::ok(rendered))
        }
        Commands::Verify {
            db,
            anchor,
            replay,
            record,
            file,
        } => {
            let mut bytes = Vec::new();
            if let Some(path) = file {
                let reader: Box<dyn Read> = if path.as_os_str() == "-" {
                    Box::new(io::stdin())
                } else {
                    Box::new(fs::File::open(path).map_err(|e| e.to_string())?)
                };
                let max = axiomem_core::schema::CONTENT_LIMIT;
                reader
                    .take((max + 1) as u64)
                    .read_to_end(&mut bytes)
                    .map_err(|e| e.to_string())?;
                if bytes.len() > max {
                    return Err("artifact exceeds the maximum record size".into());
                }
            }
            let report = TeamStore::verify_with(
                &db,
                axiomem_core::VerifyOptions {
                    anchor: anchor.as_deref(),
                    replay,
                    record: record.as_deref().map(|id| (id, bytes.as_slice())),
                },
            )
            .map_err(|e| e.to_string())?;
            Ok(RunOutcome::ok(pretty(
                &serde_json::to_value(report).unwrap(),
            )))
        }
        Commands::Demo { db, scenario, stop } => {
            let case = match scenario {
                DemoScenario::Workflow => workflow_scenario(),
                DemoScenario::Release => release_scenario(),
                DemoScenario::Research => research_scenario(),
            };
            let head = case.apply(&db, stop).map_err(|e| e.to_string())?;
            let name = match scenario {
                DemoScenario::Workflow => "workflow",
                DemoScenario::Release => "release",
                DemoScenario::Research => "research",
            };
            Ok(RunOutcome::ok(pretty(&json!({
                "created": db,
                "scenario": name,
                "head": head,
                "hint": format!("Run: axiomem trace {}", db.display()),
            }))))
        }
        Commands::Mcp {
            db,
            actor,
            read_only,
            call_log_dir,
        } => {
            mcp::run_stdio_server(&db, &actor, read_only, call_log_dir.as_deref())?;
            Ok(RunOutcome::empty())
        }
        Commands::Bench {
            datasets,
            baseline,
            output,
            update_baseline,
            fail_on_regression,
            format,
        } => {
            let report = run_all_benchmarks(&datasets).map_err(|e| e.to_string())?;
            let diff = if !update_baseline && baseline.is_file() {
                let base_raw = fs::read_to_string(&baseline)
                    .map_err(|e| format!("failed to read baseline {}: {e}", baseline.display()))?;
                let base_report: BenchmarkReport = serde_json::from_str(&base_raw)
                    .map_err(|e| format!("invalid baseline JSON {}: {e}", baseline.display()))?;
                Some(compare_with_baseline(&base_report, &report))
            } else {
                None
            };

            let report_json = pretty(&serde_json::to_value(&report).unwrap());
            if let Some(out_path) = output {
                fs::write(&out_path, format!("{report_json}\n"))
                    .map_err(|e| format!("failed to write report {}: {e}", out_path.display()))?;
            }
            if update_baseline {
                if !report.safety_gates.all_zero() {
                    return Err(
                        "refusing to update baseline while Hard Safety Gates are non-zero".into(),
                    );
                }
                if let Some(parent) = baseline.parent() {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                fs::write(&baseline, format!("{report_json}\n"))
                    .map_err(|e| format!("failed to write baseline {}: {e}", baseline.display()))?;
            }

            let exit_code = match &diff {
                Some(d) if d.should_fail(fail_on_regression) => 3,
                None if !report.safety_gates.all_zero() => 3,
                _ => 0,
            };

            let rendered = match format {
                BenchOutput::Table => render_report(&report, diff.as_ref()),
                BenchOutput::Json => pretty(&json!({
                    "report": report,
                    "comparison": diff,
                })),
            };
            Ok(RunOutcome {
                stdout: Some(rendered),
                exit_code,
            })
        }
        Commands::QueryFacts { input } => {
            let raw = fs::read_to_string(&input)
                .map_err(|e| format!("failed to read fact graph {}: {e}", input.display()))?;
            let req: fact_graph::FactGraphRequest =
                serde_json::from_str(&raw).map_err(|e| format!("invalid fact graph JSON: {e}"))?;
            let resp = fact_graph::run_fact_queries(&req).map_err(|e| e.to_string())?;
            Ok(RunOutcome::ok(
                serde_json::to_string(&resp).map_err(|e| e.to_string())?,
            ))
        }
    }
}

fn parse_payload(raw: &str) -> Result<Value, String> {
    let text = if raw == "-" {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| format!("failed to read stdin: {e}"))?;
        buf
    } else {
        raw.to_string()
    };
    axiomem_core::parse_unique_json(&text).map_err(|e| format!("invalid JSON payload: {e}"))
}

fn pretty(val: &Value) -> String {
    serde_json::to_string_pretty(val).unwrap_or_else(|_| val.to_string())
}
