use std::fs;
use std::future::{Future, pending};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use std::collections::{BTreeSet, HashMap};

use chrono::Utc;
use clap::CommandFactory;

use crate::state::{DemoScenarioLink, File, FileId, FileKind, Source};

pub mod assets;
pub mod block_map;
pub mod blocks;
pub mod cli;
pub mod config;
pub mod config_cli;
pub mod diff;
pub mod error;
pub mod events;
pub mod exit;
pub mod history;
pub mod launch;
pub mod logging;
pub mod pr;
pub mod prefs;
pub mod proposal_diff;
pub mod proxy;
pub mod relay;
pub mod render;
pub mod server;
pub mod sse;
pub mod state;
pub mod template;
pub mod transcript;
pub mod update;
pub mod verdict;

pub use config::{Config, ConfigOverrides};
pub use error::{DiscussError, Result};
pub use events::{Event, EventEmitter, EventKind};
pub use exit::exit_code_for_error;
pub use launch::{SystemBrowserLauncher, announce_listening, loopback_url, session_endpoints};
pub use logging::init_tracing;
pub use render::render;
pub use server::{AppState, bind_loopback_listeners, serve, serve_listener, serve_with_ready};
pub use sse::{BroadcastEvent, EventBus};
pub use template::render_page;
pub use transcript::{
    Transcript, TranscriptThread, build_transcript, build_transcript_with_source,
};
pub use verdict::{Verdict, VerdictConfig, VerdictOption, VerdictStyle};

/// Legacy fixed port retained for callers that explicitly pin a session port.
pub const DEFAULT_PORT: u16 = 7777;

pub const AGENT_INSTRUCTIONS: [&str; 4] = [
    "Use payload.endpoints; do not assume port 7777.",
    "On thread.created, POST thinking to threadActivityTemplate before working. On reply.added, fetch state first; if resolved, decide whether a response warrants reopening via unresolveTemplate before posting thinking. Renew before 120 seconds, POST replying before a take, and idle if no take follows on an open thread. If activity returns 409 thread_resolved, re-fetch context and decide whether to reopen; do not send idle to a still-resolved thread.",
    "If you edited the reviewed document, you may pre-annotate it: POST createThread with kind=\"agent\" to leave leading takes; use blocksTemplate to compute anchors.",
    "Post concise takes; resolve answered threads via resolveTemplate with resolvedBy=agent only after required work is complete; reopen resolved threads via unresolveTemplate before responding to clarifications; stop when session.done is received.",
];

pub async fn run(args: cli::Args) -> Result<()> {
    run_with_shutdown(args, pending()).await
}

pub async fn run_with_shutdown<F>(args: cli::Args, shutdown: F) -> Result<()>
where
    F: Future<Output = ()> + Send + 'static,
{
    let cli::Args {
        port,
        no_open,
        no_save,
        history_dir,
        share,
        no_share,
        verdict_options,
        verdict_prompt,
        files,
        command,
    } = args;

    if command.is_none() && files.is_empty() && stdin_is_terminal() {
        eprintln!("{}", cli::Args::command().render_long_help());
        std::process::exit(exit::EXIT_CONFIG_ERROR);
    }

    // `discuss config` runs before the config is resolved or logging starts,
    // so a broken setting can still be listed and repaired.
    if let Some(cli::Commands::Config(config_args)) = command {
        let run_flags = port.is_some()
            || no_open
            || no_save
            || history_dir.is_some()
            || share
            || no_share
            || verdict_options.is_some()
            || verdict_prompt.is_some();
        if !files.is_empty() || run_flags {
            return Err(DiscussError::ConfigError {
                message: "`discuss config` does not accept files or review flags - run \
                          `discuss config` on its own"
                    .to_string(),
            });
        }
        return config_cli::run(config_args);
    }

    // PR also accepts these flags after the URL. As with the top-level
    // flags, the last explicit choice overrides earlier settings.
    let mut share_override = (share || no_share).then_some(share);
    if let Some(cli::Commands::Pr(pr)) = &command {
        if pr.share || pr.no_share {
            share_override = Some(pr.share);
        }
        if !files.is_empty() {
            return Err(DiscussError::ConfigError {
                message: "`discuss pr` does not accept positional files".to_string(),
            });
        }
        if verdict_options.is_some() || verdict_prompt.is_some() {
            return Err(DiscussError::ConfigError {
                message: "`discuss pr` does not accept --verdict-options or --verdict-prompt"
                    .to_string(),
            });
        }
    }

    let config = Config::resolve(ConfigOverrides {
        port,
        auto_open: no_open.then_some(false),
        history_dir,
        no_save: no_save.then_some(true),
        share: share_override,
        ..ConfigOverrides::default()
    })?;
    init_tracing(&config)?;
    tracing::debug!("tracing initialized");

    let verdict_config = if let Some(spec) = verdict_options {
        Some(verdict::parse_verdict_config(&spec, verdict_prompt)?)
    } else {
        if verdict_prompt.is_some() {
            eprintln!("warning: --verdict-prompt ignored without --verdict-options");
        }
        None
    };

    match command {
        Some(cli::Commands::Update(update_args)) => {
            if update_args.check {
                eprintln!("{}", update::check()?);
            } else {
                eprintln!("{}", update::install(update_args.yes)?);
            }

            Ok(())
        }
        Some(cli::Commands::Diff(diff_args)) => {
            run_review_session(files, Some(diff_args), verdict_config, &config, shutdown).await
        }
        Some(cli::Commands::Config(_)) => unreachable!("`discuss config` returns before this"),
        Some(cli::Commands::Pr(pr_args)) => {
            let identity = pr::GithubPrUrl::parse(&pr_args.url)?;
            Box::pin(run_pr_session(identity, pr_args.unified, &config, shutdown)).await
        }
        Some(cli::Commands::Demo) => {
            if !files.is_empty() {
                return Err(DiscussError::ConfigError {
                    message: "`discuss demo` does not accept file arguments - run `discuss demo` \
                              on its own, or review the files without the demo subcommand"
                        .to_string(),
                });
            }
            refuse_sharing(&config, "the demo")?;
            run_demo_session(verdict_config, &config, shutdown).await
        }
        None => {
            if let Some(upstream) = live_url_argument(&files)? {
                refuse_sharing(&config, "a live website review")?;
                let upstream_url = files[0].to_string_lossy().into_owned();
                run_live_session(upstream, upstream_url, verdict_config, &config, shutdown).await
            } else {
                run_review_session(files, None, verdict_config, &config, shutdown).await
            }
        }
    }
}

async fn run_pr_session<F>(
    identity: pr::GithubPrUrl,
    unified: u32,
    config: &Config,
    shutdown: F,
) -> Result<()>
where
    F: Future<Output = ()> + Send + 'static,
{
    // Keep the loader's large joined command futures off the caller's stack,
    // especially the smaller default Windows executable stack in debug builds.
    let bundle = Box::pin(pr::load_pr(&identity, unified)).await?;
    let files_count = bundle.files.len() + 1;
    let import_body = serde_json::to_vec(&bundle).map_err(|error| DiscussError::PrError {
        message: format!("could not encode the loaded PR: {error}"),
    })?;
    let source = Source {
        files: vec![File {
            id: FileId(pr::PR_OVERVIEW_FILE_ID.to_string()),
            path: "pr-overview.md".to_string(),
            kind: FileKind::Markdown,
            content:
                "# Loading pull request\n\nDiscuss is importing this pull request through your authenticated `gh` CLI.\n"
                    .to_string(),
        }],
    };
    let secret = random_hex_secret();
    let mut app_state = AppState::for_process()
        .with_source(source)
        .with_pr_session(identity.clone(), secret.clone())
        .with_transcription_command(if config.share {
            None
        } else {
            config.transcription_command.clone()
        })
        .with_no_save(config.no_save)
        .with_idle_timeout_secs(config.idle_timeout_secs);
    if let Some(history_dir) = config.history_dir.clone() {
        app_state = app_state.with_history_dir(history_dir);
    }
    let shared = if config.share {
        let session = relay::register(&config.relay_url).await?;
        let details = SharedStartup::new(&session, config);
        app_state = app_state.with_relay(session);
        Some(details)
    } else {
        None
    };
    let emitter = app_state.emitter.clone();
    let ready_state = app_state.clone();
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, config.port.unwrap_or(0)));
    server::serve_with_ready(
        addr,
        app_state,
        shutdown,
        pr_session_ready_callback(
            emitter,
            ready_state,
            PrStartup {
                identity,
                secret,
                import_body,
                files_count,
                unified,
                shared,
            },
            config.auto_open && !config.share,
        ),
    )
    .await
}

fn random_hex_secret() -> String {
    let bytes = rand::random::<[u8; 32]>();
    let mut secret = String::with_capacity(64);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(secret, "{byte:02x}");
    }
    secret
}

struct PrStartup {
    identity: pr::GithubPrUrl,
    secret: String,
    import_body: Vec<u8>,
    files_count: usize,
    unified: u32,
    shared: Option<SharedStartup>,
}

fn pr_session_ready_callback(
    emitter: Arc<EventEmitter<Box<dyn Write + Send>>>,
    app_state: AppState,
    startup: PrStartup,
    auto_open: bool,
) -> impl FnOnce(SocketAddr) {
    move |listening_addr| {
        let url = launch::loopback_url(listening_addr);
        let started_at = Utc::now();
        let import_url = format!("{url}/api/pr/import");
        let mut endpoints = launch::session_endpoints(&url);
        endpoints["prImport"] = serde_json::json!(import_url);
        let mut payload = serde_json::json!({
            "url": url,
            "apiBaseUrl": url,
            "endpoints": endpoints,
            "agentInstructions": pr::agent_instructions(),
            "mode": "pr",
            "prUrl": startup.identity.canonical_url(),
            "prSessionSecret": startup.secret,
            "prImportMode": "automatic",
            "unified": startup.unified,
            "source_file": "pr-overview.md",
            "files_count": startup.files_count,
            "started_at": started_at.to_rfc3339(),
        });
        if let Some(shared) = &startup.shared {
            payload["publicUrl"] = serde_json::json!(shared.public_url);
        }
        if let Err(error) = emitter.emit(&Event {
            kind: EventKind::SessionStarted,
            at: started_at,
            payload,
        }) {
            tracing::warn!(%url, error = %error, "failed to emit PR session.started event");
        }
        tokio::spawn(post_automatic_pr_import(
            app_state,
            import_url,
            startup.secret,
            startup.import_body,
            None,
        ));
        let launcher = launch::SystemBrowserLauncher;
        if let Err(error) =
            launch::announce_listening(&mut io::stderr(), &launcher, &url, auto_open)
        {
            tracing::warn!(%url, error = %error, "failed to write listening URL to stderr");
        }
        if let Some(shared) = startup.shared {
            shared.announce();
        }
    }
}

async fn post_automatic_pr_import(
    app_state: AppState,
    import_url: String,
    secret: String,
    body: Vec<u8>,
    demo_take: Option<(String, String)>,
) {
    let result = async {
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .map_err(|error| format!("could not create loopback HTTP client: {error}"))?;
        let response = client
            .post(import_url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .bearer_auth(secret)
            .body(body)
            .send()
            .await
            .map_err(|error| format!("could not reach the local import endpoint: {error}"))?;
        if !response.status().is_success() {
            let status = response.status();
            let detail = response
                .text()
                .await
                .unwrap_or_else(|_| "response body unavailable".to_string());
            return Err(format!("local import returned {status}: {detail}"));
        }
        if let Some((take_url, text)) = demo_take {
            let response = client
                .post(take_url)
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(
                    serde_json::to_vec(&serde_json::json!({ "text": text })).map_err(|error| {
                        format!("could not encode the bundled demo PR take: {error}")
                    })?,
                )
                .send()
                .await
                .map_err(|error| format!("could not seed the bundled demo PR take: {error}"))?;
            if !response.status().is_success() {
                let status = response.status();
                let detail = response
                    .text()
                    .await
                    .unwrap_or_else(|_| "response body unavailable".to_string());
                return Err(format!("demo PR take returned {status}: {detail}"));
            }
        }
        Ok::<(), String>(())
    }
    .await;
    if let Err(error) = result {
        eprintln!("pull request error: automatic PR import failed: {error}");
        tracing::error!(%error, "automatic PR import failed");
        app_state.signal_shutdown();
    }
}

/// Runs all three bundled demo scenarios from one process. The tour, the
/// synthetic PR, and the local-app review each use an isolated real AppState;
/// five listeners are acquired together so every advertised URL is live and
/// loopback-only or startup fails without partial readiness.
async fn run_demo_session<F>(
    verdict_config: Option<verdict::VerdictConfig>,
    config: &Config,
    shutdown: F,
) -> Result<()>
where
    F: Future<Output = ()> + Send + 'static,
{
    let (pr_identity, pr_import_body) = server::demo::demo_pr_import()?;
    let requested = demo_listener_addrs(config.port)?;
    let mut listeners = server::bind_loopback_listeners(&requested)
        .await?
        .into_iter();
    let (tour_listener, tour_addr) = listeners.next().expect("tour listener");
    let (pr_listener, pr_addr) = listeners.next().expect("PR listener");
    let (local_api_listener, local_api_addr) = listeners.next().expect("local API listener");
    let (app_listener, app_addr) = listeners.next().expect("demo app listener");
    let (proxy_listener, proxy_addr) = listeners.next().expect("proxy listener");

    let tour_url = launch::loopback_url(tour_addr);
    let pr_url = launch::loopback_url(pr_addr);
    let local_api_url = launch::loopback_url(local_api_addr);
    let app_url = format!("{}/", launch::loopback_url(app_addr));
    let proxy_url = launch::loopback_url(proxy_addr);
    let scenarios = [
        (
            "tour",
            "Feature tour",
            "Markdown, diffs, images, and a static prototype",
            &tour_url,
        ),
        (
            "pr",
            "Example PR",
            "Discuss a pull request with synthetic GitHub data",
            &pr_url,
        ),
        (
            "local-app",
            "Local app",
            "Inspect a bundled running SPA through the live proxy",
            &local_api_url,
        ),
    ];
    let links_for = |active: &str| {
        scenarios
            .iter()
            .map(|(id, label, description, url)| DemoScenarioLink {
                id: (*id).to_string(),
                label: (*label).to_string(),
                description: (*description).to_string(),
                url: (*url).to_string(),
                active: *id == active,
            })
            .collect::<Vec<_>>()
    };

    let (tour_source, tour_file_bytes) = server::demo::demo_source();
    let files_count = tour_source.files.len();
    let tour_state = AppState::for_process()
        .with_source(tour_source)
        .with_file_bytes(tour_file_bytes)
        .with_verdict_config(verdict_config)
        .with_completion_scope("demo-tour")
        .with_demo_scenarios(links_for("tour"))
        .with_offline_demo()
        .with_no_save(true)
        .with_idle_timeout_secs(0);

    let pr_secret = random_hex_secret();
    let pr_state = AppState::for_process()
        .with_shared_demo_lifecycle(&tour_state)
        .with_source(Source {
            files: vec![File {
                id: FileId(pr::PR_OVERVIEW_FILE_ID.to_string()),
                path: "pr-overview.md".to_string(),
                kind: FileKind::Markdown,
                content: "# Loading synthetic demo PR\n\nNo GitHub connection is used.\n"
                    .to_string(),
            }],
        })
        .with_pr_session(pr_identity, pr_secret.clone())
        .with_completion_scope("demo-pr")
        .with_demo_scenarios(links_for("pr"))
        .with_offline_demo()
        .with_no_save(true)
        .with_idle_timeout_secs(0);

    let local_state = AppState::for_process()
        .with_shared_demo_lifecycle(&tour_state)
        .with_source(Source {
            files: vec![File {
                id: FileId("f-1".to_string()),
                path: "Bundled Ledgerly local app".to_string(),
                kind: FileKind::Html,
                content: String::new(),
            }],
        })
        .with_live_frame_url(format!("{proxy_url}/"))
        .with_completion_scope("demo-local-app")
        .with_demo_scenarios(links_for("local-app"))
        .with_offline_demo()
        .with_no_save(true)
        .with_idle_timeout_secs(0);

    let tour_seeded = server::demo::seed_demo_threads(&tour_state);
    server::demo::spawn_demo_responder(
        tour_state.clone(),
        tour_seeded,
        server::demo::DEMO_RESPONSE_DELAY,
    );
    server::demo::spawn_demo_responder(
        pr_state.clone(),
        Vec::new(),
        server::demo::DEMO_RESPONSE_DELAY,
    );
    server::demo::spawn_demo_responder(
        local_state.clone(),
        Vec::new(),
        server::demo::DEMO_RESPONSE_DELAY,
    );

    let live_proxy = proxy::LiveProxy::new(
        url::Url::parse(&app_url).expect("loopback app URL should parse"),
        proxy_url.clone(),
        local_api_url.clone(),
    )?;
    let import_url = format!("{pr_url}/api/pr/import");
    let take_url = format!(
        "{pr_url}/api/threads/{}/takes",
        server::demo::DEMO_PR_IMPORTED_THREAD_ID
    );
    tokio::spawn(post_automatic_pr_import(
        pr_state.clone(),
        import_url,
        pr_secret,
        pr_import_body,
        Some((take_url, server::demo::DEMO_PR_LOCAL_TAKE.to_string())),
    ));

    session_ready_callback(
        tour_state.emitter.clone(),
        server::demo::DEMO_MODE,
        server::demo::DEMO_SOURCE_LABEL.to_string(),
        files_count,
        Vec::new(),
        config.auto_open,
        SessionReadyDetails::Demo(serde_json::json!({
            "scenarios": scenarios.iter().map(|(id, label, description, url)| serde_json::json!({
                "id": id,
                "label": label,
                "description": description,
                "url": url,
            })).collect::<Vec<_>>(),
            "examplePrUrl": pr_url,
            "localAppReviewUrl": local_api_url,
            "localAppUpstreamUrl": app_url,
            "localAppProxyUrl": proxy_url,
        })),
    )(tour_addr);

    let proxy_shutdown = tour_state.subscribe_shutdown();
    let app_shutdown = tour_state.subscribe_shutdown();
    let lifecycle = tour_state.clone();
    let result = tokio::try_join!(
        server::serve_listener(tour_listener, tour_state, shutdown),
        server::serve_listener(pr_listener, pr_state, pending()),
        server::serve_listener(local_api_listener, local_state, pending()),
        server::demo::serve_demo_app_listener(app_listener, app_shutdown),
        proxy::serve_proxy_listener(proxy_listener, live_proxy, proxy_shutdown),
    );
    // Wake detached canned responders even when one listener failed and
    // try_join dropped the remaining server futures.
    lifecycle.signal_shutdown();
    result?;
    Ok(())
}

fn demo_listener_addrs(base_port: Option<u16>) -> Result<Vec<SocketAddr>> {
    let ports = match base_port {
        Some(base) => (0..5)
            .map(|offset| {
                base.checked_add(offset).ok_or_else(|| DiscussError::ConfigError {
                    message: format!(
                        "--port {base} cannot be used for demo because five adjacent loopback ports are required"
                    ),
                })
            })
            .collect::<Result<Vec<_>>>()?,
        None => vec![0; 5],
    };
    Ok(ports
        .into_iter()
        .map(|port| SocketAddr::from((Ipv4Addr::LOCALHOST, port)))
        .collect())
}

async fn run_review_session<F>(
    files: Vec<PathBuf>,
    diff_args: Option<cli::DiffArgs>,
    verdict_config: Option<verdict::VerdictConfig>,
    config: &Config,
    shutdown: F,
) -> Result<()>
where
    F: Future<Output = ()> + Send + 'static,
{
    // In diff mode a bare invocation reviews the diff alone; stdin is only
    // read when explicitly requested with `-`.
    let inputs = if diff_args.is_some() && files.is_empty() {
        Vec::new()
    } else {
        resolve_inputs(files)?.expect("no-input case is short-circuited before tracing init")
    };

    let diff_output = match &diff_args {
        Some(diff_args) => {
            let limit_bytes = diff_args
                .max_diff_bytes
                .or(config.max_diff_bytes)
                .unwrap_or(diff::DEFAULT_DIFF_SIZE_LIMIT_BYTES);
            let limit_bytes = if limit_bytes == 0 {
                usize::MAX
            } else {
                limit_bytes
            };
            let output = diff::run_git_diff(diff_args.unstaged, &diff_args.args, limit_bytes)?;
            if output.files.is_empty() {
                return Err(DiscussError::DiffError {
                    message: "no changes to review".to_string(),
                });
            }
            Some(output)
        }
        None => None,
    };

    let mode = match (&diff_output, inputs.is_empty()) {
        (None, _)
            if inputs
                .first()
                .is_some_and(|input| input.kind == FileKind::Html) =>
        {
            "html"
        }
        (None, _) => "markdown",
        (Some(_), true) => "diff",
        (Some(_), false) => "mixed",
    };
    let git_args = diff_output
        .as_ref()
        .map(|output| output.git_args.clone())
        .unwrap_or_default();

    let primary_source_path = inputs.iter().find_map(|input| input.source_path.clone());
    let mut session_files = inputs;
    if let Some(output) = diff_output {
        session_files.extend(output.files.into_iter().map(|file| FileInput {
            content: file.content,
            file_bytes: None,
            source_path: None,
            source_file: file.path,
            kind: FileKind::Diff,
        }));
    }

    let files_count = session_files.len();
    let session_source_label = if mode == "diff" {
        format!("git {}", git_args.join(" "))
    } else if files_count > 1 {
        format!("multi-{files_count}-files")
    } else {
        session_files
            .first()
            .map(|file| file.source_file.clone())
            .unwrap_or_else(|| "<stdin>".to_string())
    };

    let mut file_bytes = HashMap::new();
    let source = Source {
        files: session_files
            .into_iter()
            .enumerate()
            .map(|(idx, input)| {
                let id = FileId(format!("f-{}", idx + 1));
                if let Some(raw) = input.file_bytes {
                    file_bytes.insert(id.clone(), raw);
                }
                File {
                    id,
                    path: input.source_file,
                    kind: input.kind,
                    content: input.content,
                }
            })
            .collect(),
    };

    let port = config.port.unwrap_or(0);
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));

    // Register before binding: a relay that cannot be reached fails the run
    // before any URL is announced.
    let relay_session = if !config.share {
        None
    } else if mode == "html" || source.files.iter().any(|file| file.kind == FileKind::Html) {
        refuse_sharing(config, "an HTML prototype review")?;
        None
    } else {
        Some(relay::register(&config.relay_url).await?)
    };
    let shared = relay_session.is_some();
    // Nobody is at this machine to see a browser open.
    let auto_open = config.auto_open && !shared;

    let mut app_state = AppState::for_process()
        .with_source(source)
        .with_file_bytes(file_bytes)
        .with_verdict_config(verdict_config)
        // A remote browser cannot accept held edits or record voice notes,
        // because both act on this machine, so a shared session has neither.
        .with_hold_agent_edits(!shared)
        .with_transcription_command(if shared {
            None
        } else {
            config.transcription_command.clone()
        })
        .with_no_save(config.no_save)
        .with_idle_timeout_secs(config.idle_timeout_secs);
    let ready_details = match relay_session {
        Some(session) => {
            let details = SessionReadyDetails::Shared(SharedStartup::new(&session, config));
            app_state = app_state.with_relay(session);
            details
        }
        None => SessionReadyDetails::Standard,
    };
    if let Some(source_path) = primary_source_path {
        app_state = app_state.with_source_path(source_path);
    }
    if let Some(history_dir) = config.history_dir.clone() {
        app_state = app_state.with_history_dir(history_dir);
    }
    let emitter = app_state.emitter.clone();

    server::serve_with_ready(
        addr,
        app_state,
        shutdown,
        session_ready_callback(
            emitter,
            mode,
            session_source_label,
            files_count,
            git_args,
            auto_open,
            ready_details,
        ),
    )
    .await
}

/// Handles a session kind that cannot be shared. Asking for it on the command
/// line is an error; a config file or environment that turns sharing on for
/// everything only gets a warning, and the review runs on this machine.
fn refuse_sharing(config: &Config, what: &str) -> Result<()> {
    if !config.share {
        return Ok(());
    }
    if config.share_source == Some(config::ShareSource::Cli) {
        return Err(DiscussError::ConfigError {
            message: format!(
                "--share cannot be used with {what} - only Markdown, diff, image and pull request reviews can be shared"
            ),
        });
    }
    let enabled_by = config
        .share_source
        .map(config::ShareSource::describe)
        .unwrap_or("share");
    eprintln!(
        "warning: sharing is on ({enabled_by}) but {what} cannot be shared; this review runs on this machine only"
    );
    Ok(())
}

#[derive(Clone, Debug)]
struct SharedStartup {
    public_url: String,
    relay_url: String,
    enabled_by: &'static str,
}

impl SharedStartup {
    fn new(session: &relay::RelaySession, config: &Config) -> Self {
        Self {
            public_url: session.public_url.clone(),
            relay_url: config.relay_url.clone(),
            enabled_by: config
                .share_source
                .map(config::ShareSource::describe)
                .unwrap_or("share"),
        }
    }

    fn announce(&self) {
        eprintln!(
            "shared review: {} - anyone with this link can take part; the session passes through {} ({})",
            self.public_url, self.relay_url, self.enabled_by
        );
    }
}

#[derive(Clone, Debug)]
struct LiveStartup {
    upstream_url: String,
    proxy_url: String,
}

enum SessionReadyDetails {
    Standard,
    Shared(SharedStartup),
    Live(LiveStartup),
    Demo(serde_json::Value),
}

async fn run_live_session<F>(
    upstream: url::Url,
    upstream_url: String,
    verdict_config: Option<verdict::VerdictConfig>,
    config: &Config,
    shutdown: F,
) -> Result<()>
where
    F: Future<Output = ()> + Send + 'static,
{
    let api_port = config.port.unwrap_or(0);
    let proxy_port = match config.port {
        Some(port) => port.checked_add(1).ok_or_else(|| DiscussError::ConfigError {
            message: "--port 65535 cannot be used for live review because the adjacent proxy port is unavailable".to_string(),
        })?,
        None => 0,
    };
    let requested = [
        SocketAddr::from((Ipv4Addr::LOCALHOST, api_port)),
        SocketAddr::from((Ipv4Addr::LOCALHOST, proxy_port)),
    ];
    let mut listeners = server::bind_loopback_listeners(&requested).await?;
    let (proxy_listener, proxy_addr) = listeners
        .pop()
        .expect("proxy listener should be returned second");
    let (api_listener, api_addr) = listeners
        .pop()
        .expect("API listener should be returned first");
    let api_url = launch::loopback_url(api_addr);
    let proxy_url = launch::loopback_url(proxy_addr);
    let frame_url = format!("{proxy_url}{}", url_route(&upstream));

    let source = Source {
        files: vec![File {
            id: FileId("f-1".to_string()),
            path: upstream_url.clone(),
            kind: FileKind::Html,
            content: String::new(),
        }],
    };
    let mut app_state = AppState::for_process()
        .with_source(source)
        .with_live_frame_url(frame_url)
        .with_verdict_config(verdict_config)
        .with_no_save(config.no_save)
        .with_idle_timeout_secs(config.idle_timeout_secs);
    if let Some(history_dir) = config.history_dir.clone() {
        app_state = app_state.with_history_dir(history_dir);
    }
    let live_proxy = proxy::LiveProxy::new(upstream, proxy_url.clone(), api_url)?;
    let emitter = app_state.emitter.clone();
    let live = LiveStartup {
        upstream_url: upstream_url.clone(),
        proxy_url: proxy_url.clone(),
    };
    session_ready_callback(
        emitter,
        "live",
        upstream_url,
        1,
        Vec::new(),
        config.auto_open,
        SessionReadyDetails::Live(live),
    )(api_addr);

    let proxy_shutdown = app_state.subscribe_shutdown();
    let api_state = app_state.clone();
    let proxy_state = app_state.clone();
    let api = async move {
        let result = server::serve_listener(api_listener, app_state, shutdown).await;
        api_state.signal_shutdown();
        result
    };
    let proxy = async move {
        let result = proxy::serve_proxy_listener(proxy_listener, live_proxy, proxy_shutdown).await;
        proxy_state.signal_shutdown();
        result
    };
    let (api_result, proxy_result) = tokio::join!(api, proxy);
    api_result?;
    proxy_result
}

fn live_url_argument(files: &[PathBuf]) -> Result<Option<url::Url>> {
    if files.len() != 1 {
        return Ok(None);
    }
    let Some(value) = files[0].to_str() else {
        return Ok(None);
    };
    let has_http_scheme = value
        .get(..7)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("http://"));
    let has_https_scheme = value
        .get(..8)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"));
    if !has_http_scheme && !has_https_scheme {
        return Ok(None);
    }
    let parsed = url::Url::parse(value).map_err(|error| DiscussError::ConfigError {
        message: format!("invalid live website URL {value:?}: {error}"),
    })?;
    if parsed.host_str().is_none() {
        return Err(DiscussError::ConfigError {
            message: format!("live website URL must include a host: {value}"),
        });
    }
    Ok(Some(parsed))
}

fn url_route(url: &url::Url) -> String {
    let mut route = url.path().to_string();
    if route.is_empty() {
        route.push('/');
    }
    if let Some(query) = url.query() {
        route.push('?');
        route.push_str(query);
    }
    if let Some(fragment) = url.fragment() {
        route.push('#');
        route.push_str(fragment);
    }
    route
}

/// Builds the readiness callback shared by normal, demo, and live sessions.
fn session_ready_callback(
    emitter: Arc<EventEmitter<Box<dyn Write + Send>>>,
    mode: &'static str,
    session_source_label: String,
    files_count: usize,
    git_args: Vec<String>,
    auto_open: bool,
    details: SessionReadyDetails,
) -> impl FnOnce(SocketAddr) {
    move |listening_addr| {
        let url = launch::loopback_url(listening_addr);
        let started_at = Utc::now();

        let mut payload = serde_json::json!({
            "url": url.clone(),
            "apiBaseUrl": url.clone(),
            "endpoints": launch::session_endpoints(&url),
            "agentInstructions": AGENT_INSTRUCTIONS,
            "mode": mode,
            "source_file": session_source_label,
            "files_count": files_count,
            "started_at": started_at.to_rfc3339(),
        });
        if !git_args.is_empty() {
            payload["git_args"] = serde_json::json!(git_args);
        }
        let mut shared = None;
        match details {
            SessionReadyDetails::Standard => {}
            SessionReadyDetails::Shared(startup) => {
                payload["publicUrl"] = serde_json::json!(startup.public_url);
                shared = Some(startup);
            }
            SessionReadyDetails::Live(live) => {
                payload["upstreamUrl"] = serde_json::json!(live.upstream_url);
                payload["proxyUrl"] = serde_json::json!(live.proxy_url);
            }
            SessionReadyDetails::Demo(extra) => {
                if let (Some(payload), Some(extra)) = (payload.as_object_mut(), extra.as_object()) {
                    payload.extend(extra.clone());
                }
            }
        }

        if let Err(error) = emitter.emit(&Event {
            kind: EventKind::SessionStarted,
            at: started_at,
            payload,
        }) {
            tracing::warn!(
                %url,
                error = %error,
                "failed to emit session.started event"
            );
        }

        let launcher = launch::SystemBrowserLauncher;
        let mut stderr = io::stderr();

        if let Err(error) = launch::announce_listening(&mut stderr, &launcher, &url, auto_open) {
            tracing::warn!(
                %url,
                error = %error,
                "failed to write listening URL to stderr"
            );
        }
        if let Some(shared) = shared {
            shared.announce();
        }
    }
}

/// Whether stdin is attached to an interactive terminal.
///
/// Uses the `is-terminal` crate instead of `std::io::IsTerminal` because on
/// Windows the std trait reports MSYS2/mintty/Git Bash pseudo-ttys (named
/// pipes such as `\\msys-*-pty*`) as non-terminals, which made bare `discuss`
/// block on stdin instead of printing help. See issue #5.
pub(crate) fn stdin_is_terminal() -> bool {
    is_terminal::IsTerminal::is_terminal(&io::stdin())
}

#[derive(Debug)]
struct FileInput {
    content: String,
    file_bytes: Option<(Vec<u8>, &'static str)>,
    source_path: Option<PathBuf>,
    source_file: String,
    kind: FileKind,
}

fn resolve_inputs(files: Vec<PathBuf>) -> Result<Option<Vec<FileInput>>> {
    if files.is_empty() {
        if stdin_is_terminal() {
            return Ok(None);
        }
        return Ok(Some(vec![read_markdown_stdin()?]));
    }

    let mut stdin_used = false;
    let mut seen_paths: BTreeSet<PathBuf> = BTreeSet::new();
    let mut inputs = Vec::with_capacity(files.len());

    for path in files {
        if path.as_os_str() == "-" {
            if stdin_used {
                return Err(DiscussError::DuplicateInputPath {
                    path: PathBuf::from("-"),
                });
            }
            stdin_used = true;
            inputs.push(read_markdown_stdin()?);
            continue;
        }

        let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
        if !seen_paths.insert(canonical) {
            return Err(DiscussError::DuplicateInputPath { path });
        }

        let source_file = source_file_for_event(&path);
        let kind = file_kind_for_path(&path);
        let (content, file_bytes) = if kind == FileKind::Image {
            (
                String::new(),
                Some((read_file_bytes(&path)?, image_mime_for_path(&path))),
            )
        } else {
            (read_markdown_file(&path)?, None)
        };
        inputs.push(FileInput {
            content,
            file_bytes,
            source_path: Some(path),
            source_file,
            kind,
        });
    }

    Ok(Some(inputs))
}

fn file_kind_for_path(path: &Path) -> FileKind {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("diff" | "patch") => FileKind::Diff,
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "svg") => FileKind::Image,
        Some("html" | "htm") => FileKind::Html,
        _ => FileKind::Markdown,
    }
}

fn image_mime_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

fn read_markdown_stdin() -> Result<FileInput> {
    let mut markdown_source = String::new();
    io::stdin()
        .read_to_string(&mut markdown_source)
        .map_err(|source| DiscussError::FileNotReadable {
            path: PathBuf::from("<stdin>"),
            source,
        })?;
    Ok(FileInput {
        content: markdown_source,
        file_bytes: None,
        source_path: None,
        source_file: "<stdin>".to_string(),
        kind: FileKind::Markdown,
    })
}

fn source_file_for_event(path: &Path) -> String {
    if let Ok(path) = path.canonicalize() {
        return path.to_string_lossy().into_owned();
    }

    path.file_name()
        .and_then(|file_name| file_name.to_str())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn read_markdown_file(path: &Path) -> Result<String> {
    fs::read_to_string(path).map_err(|source| map_file_read_error(path, source))
}

fn read_file_bytes(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).map_err(|source| map_file_read_error(path, source))
}

fn map_file_read_error(path: &Path, source: io::Error) -> DiscussError {
    match source.kind() {
        io::ErrorKind::NotFound => DiscussError::FileNotFound {
            path: path.to_path_buf(),
        },
        _ => DiscussError::FileNotReadable {
            path: path.to_path_buf(),
            source,
        },
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn pr_startup_future_size() {
        let identity =
            crate::pr::GithubPrUrl::parse("https://github.com/codesoda/discuss-cli/pull/64")
                .unwrap();
        let config = crate::Config::default();
        let future = super::run_pr_session(identity.clone(), 10, &config, std::future::pending());
        assert!(
            std::mem::size_of_val(&future) < 16 * 1024,
            "PR startup future is {} bytes",
            std::mem::size_of_val(&future)
        );
    }
    use super::*;

    use tempfile::tempdir;

    #[test]
    fn sole_http_or_https_argument_selects_live_mode_and_preserves_route() {
        for (value, expected) in [
            ("http://localhost:3000/", "http://localhost:3000/"),
            (
                "https://example.test/path?q=1#section",
                "https://example.test/path?q=1#section",
            ),
            ("HTTP://localhost:3000/", "http://localhost:3000/"),
        ] {
            let parsed = live_url_argument(&[PathBuf::from(value)])
                .expect("URL should parse")
                .expect("URL should select live mode");
            assert_eq!(parsed.as_str(), expected);
        }
        let parsed = live_url_argument(&[PathBuf::from("https://example.test/path?q=1#section")])
            .unwrap()
            .unwrap();
        assert_eq!(url_route(&parsed), "/path?q=1#section");
    }

    #[test]
    fn paths_and_multiple_arguments_do_not_select_live_mode() {
        assert!(
            live_url_argument(&[PathBuf::from("review.md")])
                .unwrap()
                .is_none()
        );
        assert!(
            live_url_argument(&[
                PathBuf::from("https://example.test"),
                PathBuf::from("notes.md")
            ])
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn demo_reserves_five_adjacent_ports_or_fails_before_binding() {
        let dynamic = demo_listener_addrs(None).expect("dynamic demo ports");
        assert_eq!(dynamic.len(), 5);
        assert!(
            dynamic
                .iter()
                .all(|addr| addr.ip().is_loopback() && addr.port() == 0)
        );

        let fixed = demo_listener_addrs(Some(4200)).expect("fixed demo ports");
        assert_eq!(
            fixed.iter().map(SocketAddr::port).collect::<Vec<_>>(),
            vec![4200, 4201, 4202, 4203, 4204]
        );
        assert!(demo_listener_addrs(Some(65_532)).is_err());
    }

    #[test]
    fn malformed_live_url_returns_config_error() {
        let error = live_url_argument(&[PathBuf::from("http://")])
            .expect_err("malformed URL should fail as configuration");
        assert!(matches!(error, DiscussError::ConfigError { .. }));
    }

    #[test]
    fn missing_markdown_file_maps_to_file_not_found() {
        let temp_dir = tempdir().expect("tempdir should be created");
        let missing_path = temp_dir.path().join("missing.md");
        let error = read_markdown_file(&missing_path).expect_err("missing file should fail");

        assert!(matches!(error, DiscussError::FileNotFound { .. }));
    }

    #[test]
    fn resolve_inputs_with_single_file_returns_file_metadata() {
        let temp_dir = tempdir().expect("tempdir");
        let path = temp_dir.path().join("plan.md");
        fs::write(&path, "# hello").expect("write fixture");

        let inputs = resolve_inputs(vec![path.clone()])
            .expect("file path should resolve")
            .expect("file path should yield input");

        assert_eq!(inputs.len(), 1);
        let input = &inputs[0];
        assert_eq!(input.content, "# hello");
        assert!(input.file_bytes.is_none());
        assert_eq!(input.source_path.as_deref(), Some(path.as_path()));
        assert!(!input.source_file.is_empty());
        assert_ne!(input.source_file, "<stdin>");
        assert_eq!(input.kind, FileKind::Markdown);
    }

    #[test]
    fn resolve_inputs_returns_each_file_in_order_with_kinds() {
        let temp_dir = tempdir().expect("tempdir");
        let plan = temp_dir.path().join("plan.md");
        let design = temp_dir.path().join("design.md");
        let patch = temp_dir.path().join("change.patch");
        let prototype = temp_dir.path().join("prototype.HTML");
        fs::write(&plan, "plan").expect("write plan");
        fs::write(&design, "design").expect("write design");
        fs::write(&patch, "diff").expect("write patch");
        fs::write(&prototype, "<button>Buy</button>").expect("write prototype");

        let inputs = resolve_inputs(vec![
            plan.clone(),
            design.clone(),
            patch.clone(),
            prototype.clone(),
        ])
        .expect("multi files should resolve")
        .expect("multi files should yield inputs");

        assert_eq!(inputs.len(), 4);
        assert_eq!(inputs[0].source_path.as_deref(), Some(plan.as_path()));
        assert_eq!(inputs[0].kind, FileKind::Markdown);
        assert_eq!(inputs[1].source_path.as_deref(), Some(design.as_path()));
        assert_eq!(inputs[1].kind, FileKind::Markdown);
        assert_eq!(inputs[2].source_path.as_deref(), Some(patch.as_path()));
        assert_eq!(inputs[2].kind, FileKind::Diff);
        assert_eq!(inputs[3].source_path.as_deref(), Some(prototype.as_path()));
        assert_eq!(inputs[3].kind, FileKind::Html);
        assert_eq!(inputs[3].content, "<button>Buy</button>");
    }

    #[test]
    fn image_extensions_are_detected_case_insensitively_with_correct_mime_types() {
        for (name, mime) in [
            ("mockup.png", "image/png"),
            ("photo.JPG", "image/jpeg"),
            ("photo.jpeg", "image/jpeg"),
            ("animation.gif", "image/gif"),
            ("screen.webp", "image/webp"),
            ("diagram.svg", "image/svg+xml"),
        ] {
            let path = Path::new(name);
            assert_eq!(file_kind_for_path(path), FileKind::Image, "{name}");
            assert_eq!(image_mime_for_path(path), mime, "{name}");
        }
    }

    #[test]
    fn resolve_inputs_loads_image_bytes_without_string_decoding() {
        let temp_dir = tempdir().expect("tempdir");
        let path = temp_dir.path().join("mockup.png");
        let fixture = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0xff];
        fs::write(&path, &fixture).expect("write image fixture");

        let inputs = resolve_inputs(vec![path])
            .expect("image path should resolve")
            .expect("image path should yield input");
        let input = &inputs[0];

        assert_eq!(input.kind, FileKind::Image);
        assert!(input.content.is_empty());
        assert_eq!(
            input
                .file_bytes
                .as_ref()
                .map(|(bytes, mime)| (bytes, *mime)),
            Some((&fixture, "image/png"))
        );
    }

    #[test]
    fn resolve_inputs_rejects_duplicate_paths() {
        let temp_dir = tempdir().expect("tempdir");
        let path = temp_dir.path().join("plan.md");
        fs::write(&path, "# hello").expect("write fixture");

        let error = resolve_inputs(vec![path.clone(), path.clone()])
            .expect_err("duplicate paths should fail");

        assert!(matches!(error, DiscussError::DuplicateInputPath { .. }));
    }
}
