Behavioral guidelines to reduce common LLM coding mistakes. Merge with project-specific instructions as needed.

**Tradeoff:** These guidelines bias toward caution over speed. For trivial tasks, use judgment.

## 1. Think Before Coding

**Don't assume. Don't hide confusion. Surface tradeoffs.**

Before implementing:

- State your assumptions explicitly. If uncertain, ask.
- If multiple interpretations exist, present them - don't pick silently.
- If a simpler approach exists, say so. Push back when warranted.
- If something is unclear, stop. Name what's confusing. Ask.

## 2. Simplicity First

**Minimum code that solves the problem. Nothing speculative.**

- No features beyond what was asked.
- No abstractions for single-use code.
- No "flexibility" or "configurability" that wasn't requested.
- No error handling for impossible scenarios.
- If you write 200 lines and it could be 50, rewrite it.

Ask yourself: "Would a senior engineer say this is overcomplicated?" If yes, simplify.

## 3. Surgical Changes

**Touch only what you must. Clean up only your own mess.**

When editing existing code:

- Don't "improve" adjacent code, comments, or formatting.
- Don't refactor things that aren't broken.
- Match existing style, even if you'd do it differently.
- If you notice unrelated dead code, mention it - don't delete it.

When your changes create orphans:

- Remove imports/variables/functions that YOUR changes made unused.
- Don't remove pre-existing dead code unless asked.

The test: Every changed line should trace directly to the user's request.

## 4. Goal-Driven Execution

**Define success criteria. Loop until verified.**

Transform tasks into verifiable goals:

- "Add validation" → "Write tests for invalid inputs, then make them pass"
- "Fix the bug" → "Write a test that reproduces it, then make it pass"
- "Refactor X" → "Ensure tests pass before and after"

For multi-step tasks, state a brief plan:

```
1. [Step] → verify: [check]
2. [Step] → verify: [check]
3. [Step] → verify: [check]
```

Strong success criteria let you loop independently. Weak criteria ("make it work") require constant clarification.

## Docs and Scratch

- Keep `docs/` evergreen. Update the owning guide when behavior changes, use stable unversioned guide names, and link to the owning guide instead of copying it. Do not include plan history, temporary status, task lists, or run evidence. Put plans, project sequencing, decisions, and unfinished work in `/.agent-artifacts/plans/`. This repository is public: do not put relay plans or relay abuse controls in `docs/` or in GitHub issues. Before removing shared history from a guide, transfer any dependencies, decisions, and unfinished work to the plan and preserve reusable contracts and checks.
- Put transient agent drafts, scratch scripts, intermediate reports, and temporary files otherwise written to `/tmp` in the ignored repo-root `/.agent-artifacts/`. Keep temporary repository clones, including shallow clones, in `/tmp`, not in `.agent-artifacts/`. Do not put credentials, private evidence, or sensitive run output in scratch. Moving a tracked file into ignored scratch appears as a deletion in Git; check the diff and links before removing it.

## Rust Patterns

- The repository is a Cargo workspace. `crates/discuss-relay-protocol` holds the wire types and binary frame codec shared with a relay; it depends on `serde` only, and its optional `ts` feature (ts-rs) must stay off by default so the `discuss` binary never builds it. Both packages are `default-members`, so plain `cargo` commands at the root cover them.
- Shared fallible APIs should use `discuss::DiscussError` and `discuss::Result`, re-exported from `src/lib.rs`.
- Keep clap argument definitions in `src/cli.rs`; `src/main.rs` should stay thin and map app errors through `discuss::exit_code_for_error`.
- Config defaults and TOML parsing live in `src/config.rs`; use `Config::from_toml_str` when parsing file contents so errors preserve the config path and line/column location.
- Use `Config::resolve(ConfigOverrides)` for full layered config resolution. Internally, file/env layers are partial so omitted keys do not reset values from lower-priority layers.
- The config command lives in `src/config_cli.rs`; inspection uses `Config::inspect_with_sources` in `src/config.rs`. Keep the `ConfigKey` list aligned with every `Config` field. Run inspection before `Config::resolve` and `init_tracing`; print listings, confirmations and notes to stderr, because stdout stays reserved for JSON events. Edit with `toml_edit` and an atomic temp-file rename. Redact sensitive keys through `ConfigKey::is_sensitive` and `redact_parse_message`.
- Runtime launch resolves `--port`/`--no-open`/`--history-dir`/`--no-save` through `ConfigOverrides`. Explicit nonzero CLI/env/TOML ports bind exactly and fail on collision; an unspecified port binds `127.0.0.1:0` directly for OS assignment. Never scan-then-bind. Use `bind_loopback_listeners` to acquire every required loopback listener before readiness, and `serve_listener` to serve an acquired API listener; partial acquisition failures must drop all listeners.
- Browser launch/status helpers live in `src/launch.rs`; write the single `review UI/API: http://127.0.0.1:<actual-port>` line to stderr after bind, call `open::that` with that exact URL only when `auto_open` remains true, and log browser-open failures with tracing warnings instead of failing the session.
- `discuss <file>` emits `session.started` from `src/lib.rs` inside the `serve_with_ready` readiness callback after all binds and before stderr announcement/browser open. Preserve existing payload fields and include `apiBaseUrl`, `endpoints` from `launch::session_endpoints`, and `agentInstructions`; omit optional `proxyUrl` unless a secondary proxy listener exists.
- Shared sessions: `share`/`relay_url` resolve through `Config` (`--share`/`--no-share`, `DISCUSS_SHARE`, `DISCUSS_RELAY_URL`), and `Config.share_source` records which layer turned sharing on. `relay::register` runs before the listener binds, so an unreachable relay fails before readiness. `AppState::with_relay` makes `serve_listener` spawn the bridge in `src/server/relay.rs`, which answers relayed requests by calling the same `Router` in-process and sends page-bus events up the socket. `relay::is_relayed` is a default-deny list: a new route stays loopback-only until it is added there, and a route that writes files, runs commands, or serves agents must never be added. The bridge re-checks the route list, the `Origin` (it must equal the public origin for non-GET), and body sizes, because the relay is not trusted to filter. `--share` on an unshareable session kind (HTML, live, `pr`, `demo`) is a config error; sharing from config or env falls back to local with a stderr warning (`refuse_sharing` in `src/lib.rs`). A shared session keeps `url`/`apiBaseUrl`/`endpoints` on loopback, adds `publicUrl` to `session.started`, never auto-opens a browser, prints one `shared review:` stderr line, keeps prefs changes in memory (`AppState::merge_session_prefs`), disables held agent edits and voice notes, and seeds `sharedSession: true` so the page hides editing controls.
- The review page doubles its event-socket reconnect delay up to 30 seconds and treats WebSocket close code 4410 as "session ended": it marks the review complete and stops reconnecting.
- Tracing initialization lives in `src/logging.rs`; `run` resolves `Config` and calls `init_tracing`, which must write only to the rolling log file because stdout is reserved for JSON events.
- Markdown rendering lives in `src/render.rs` as pure `render(&str) -> String`; configure Comrak there, and keep the dependency on `default-features = false` unless a future story explicitly needs CLI/syntax-highlighting features.
- Bundled page-shell rendering lives in `src/template.rs`; call `render_page(rendered_markdown, initial_state_json)` after markdown rendering to preserve `discuss.html` while injecting `#doc-content` and seeding `window.__DISCUSS_INITIAL_STATE__`.
- `src/template.rs` must target the real `#doc-content` section after `<body>` because the template's top instructional comment also mentions `<section id="doc-content">`.
- The temporary review preview at `/?ui=next` embeds `assets/ui/index.html` for regular file and live sessions; PR reviews and the demo still use the legacy shell. See `web/README.md` for the pinned frontend build and drift checks. Change source in `web/`, then regenerate the committed HTML; do not make Cargo or the installers run Node. Keep the preview's five injection markers empty and ordered in source. Rust fills them with script-safe state, preferences, the Mermaid shim and rendered content. Keep server-stamped anchors, the review WebSocket contract and the existing limits on shared features.
- Bundled browser assets live in `assets/` and are exposed through `src/assets.rs`; `render_page` inlines the Mermaid shim, while `assets::mermaid_js()` provides the minified asset for later static routes. Demo-session fixtures are the one carve-out: they are session *inputs*, not browser assets, so they live in `assets/demo/` and are embedded by `src/server/demo.rs` (which also embeds `docs/demo.gif` directly, rather than duplicating a 3 MB blob). Keep them out of `src/assets.rs`.
- Static browser asset routes live in `src/server.rs`; keep them exact-path, serve from `src/assets.rs`, and include `Cache-Control: public, max-age=86400`.
- Image files are read once as bytes during session loading, keep `File.content` empty, and are served only through `GET /api/files/{id}/raw` with the extension-derived image MIME type, an execution-blocking `Content-Security-Policy: sandbox`, and the standard one-day cache header. Rendered image URLs include a content-hash query so reused ports/file ids cannot show stale bytes across sessions. Unknown and non-image ids return structured 404 JSON.
- `GET /api/files/{id}/download` in `src/server/pages.rs` serves a file's current in-memory content (block edits and `/api/source` updates included; images as their original bytes) with `Content-Disposition: attachment`, `Cache-Control: no-store`, `nosniff`, and `Content-Security-Policy: sandbox`. Build the header with `response::attachment_disposition`, which keeps the whole value ASCII (plain `filename` plus UTF-8 `filename*`) because the relay bridge drops non-ASCII header values. Names are the path's base name; diff panes not already ending in `.diff`/`.patch` get `.diff`, and `<stdin>` becomes `stdin.md`. Live sessions return 404 `not_downloadable`. The route is relayed, so a shared viewer can download the full source, including content the page does not render. The page's `#download-file` link is synced in `activateFileUi`, hidden after Done, and hidden in live sessions through the `liveSession: true` seed flag that `render_root_page` sets from `AppState::is_live`.
- State protocol types live in `src/state/types.rs`; keep serde field names camelCase, serialize `ThreadId` transparently as a string, and encode new-thread draft anchor ranges as `"start-end"` JSON object keys.
- Image thread coordinates use basis points (`0..=10000`). Legacy `imageAnchor: {xPct, yPct}` remains a point; optional `xEndPct` and `yEndPct` together define a rectangle from top-left to bottom-right. Validate both ends, bounds, and strictly positive dimensions. Require image anchors exactly for image files, reject them for text/diff files, and assign a monotonic per-file pin number (including soft-deleted history) into both paragraph anchor fields while holding the state write lock.
- Process-local review state lives in `src/state/store.rs`; use `State::new_shared()` for `Arc<RwLock<State>>`, mutate through typed accessors, and call `snapshot()` for the active browser/API state while soft-deleted threads stay preserved internally.
- Transcript building lives in `src/transcript.rs`; use `build_transcript(&State)` for Done/history payloads so all threads, including soft-deleted ones, are emitted in document order.
- Stdout JSON events live in `src/events.rs`; route all machine-readable stdout writes through `EventEmitter` and keep human-readable output on stderr or tracing.
- Browser SSE broadcasts live in `src/sse.rs`; use `EventBus` as an `Arc`-friendly Tokio broadcast wrapper alongside `SharedState`, and keep `BroadcastEvent` distinct from stdout `Event`.
- Axum server bootstrap lives in `src/server.rs`; use `AppState::for_process()` for production shared state and `serve(addr, app_state, shutdown)` for the 127.0.0.1-only graceful server wrapper.
- Attach the already-read markdown source to server state with `AppState::with_markdown_source(...)`; `GET /` renders that source and seeds the page from `State::snapshot()` on each request. `POST /api/source` must reject image targets with `validation_error`; static HTML targets accept `html` in memory, but live sessions are rejected.
- Browser state API routes should serialize `State::snapshot()` directly so `GET /api/state` and initial page hydration share the same JSON shape.
- `discuss.html` hydrates state seed-first from `window.__DISCUSS_INITIAL_STATE__`, falling back to `GET /api/state`; keep `normalizeState` adapting server `StateSnapshot` fields into the legacy `userThreads`/`followups` renderer shape until the REST/SSE frontend migration is complete.
- `discuss.html` must not use `localStorage`: every session binds a fresh ephemeral port, so browser storage is scoped to one run. Review state flows through the server seed, REST mutation helpers, SSE updates, and the in-memory `currentState` mirror only (`src/template.rs::bundled_template_hydrates_state_from_seed_or_api` asserts the page has no `localStorage`).
- Durable UI preferences live in `src/prefs.rs` (`~/.discuss/prefs.json`, typed `UiPrefs` with a `Theme` enum; `AppState::with_prefs_path` overrides the path in tests). The server injects them as `window.__DISCUSS_PREFS__` for every non-demo session (`template::render_page` skips the script for `None`); the page reads them through `discussReadPref` and writes them with `discussWritePref`, which updates the in-page copy and POSTs the change to `/api/prefs`. Add a new preference as a `UiPrefs` field and read it through the helper.
- `discuss.html` opens its `/api/ws` WebSocket only after hydration and initial render, and reconnects when it closes; incremental event handlers must be idempotent because the mutating tab receives its own event echo after optimistic UI updates. The page does not use `EventSource` or send heartbeat requests.
- Server-backed thread mutations in `discuss.html` should use `apiJson` and `threadApiPath` with optimistic state snapshots and rollback on HTTP failure; do not reintroduce `saveState` for threads/replies/resolutions/deletes.
- Browser REST mutation failures in `discuss.html` should restore user input, rollback optimistic state, and call `showMutationError(...)` with a Retry closure instead of using `alert()` or dropping text.
- There is no v1 delete-reply endpoint, so the browser should not offer local-only follow-up deletion unless a matching REST API is added.
- The review page event socket lives in `src/server/pages.rs` at `GET /api/ws`; it subscribes with `EventBus::subscribe_page`, sends each `BroadcastEvent` as one `{kind, payload}` text message, and closes when `AppState::subscribe_shutdown()` fires. A WebSocket upgrade is a GET that browsers do not restrict by origin, so the handler must keep its `request_origin_allowed` check. The server pings each page socket every 20 seconds and drops one that has been silent for two intervals, so a tab that vanishes without a close stops counting as an open page; every send has a timeout for the same reason.
- Agent-facing SSE streaming lives in `src/server/pages.rs` at `GET /api/events`; subscribe to `AppState.bus`, emit `BroadcastEvent.kind` as the SSE event name with the JSON payload as `data`, and break the stream when `AppState::subscribe_shutdown()` fires.
- Review state changes (threads, replies, takes, resolutions, deletes, drafts) bump `State::review_revision`, which `StateSnapshot.reviewRevision` reports. Publish their events with `EventBus::publish_review` while still holding the State write guard, so page-socket publication order matches commit order. Only the `/api/ws` page socket gets `reviewRevision` in review payloads; agent SSE streams keep their payloads. The page socket sends `stream.sync {reviewRevision}` on subscribe and after broadcast lag. `discuss.html` treats each sync as a signal to re-read `/api/state`: it buffers review events while the read is in flight, drops events at or below the applied revision, defers adoption while optimistic mutations run, and keeps dirty drafts and unsent editor text.
- `POST /api/prefs` in `src/server/prefs.rs` takes a partial patch of UI preferences, validates every key, merges it into the stored file under a process-wide lock with an atomic rename, and returns the merged set; it emits no SSE or stdout events, stays allowed after Done so the theme still toggles on a completed session, and merges in memory without writing for offline demo sessions, which also render with default preferences.
- Idle detection is configured on `AppState` with `with_idle_timeout_secs(...)`; `0` disables the server-start idle task, and `prompt.suggest_done` is stdout-only rather than an SSE broadcast. The review page opens `/api/ws`; each such socket holds an `OpenPageGuard`, and no prompt fires while one is open. `/api/events` readers (agents) do not count. The prompt fires once per quiet stretch; a mutation or page open/close starts a new stretch. There is no heartbeat route.
- `serve_with_ready` exits on either its external shutdown future or the internal `AppState` shutdown signal; routes hit after shutdown is signaled should return structured 503 when the listener has not already closed.
- Successful state-mutation handlers in `src/server.rs` must call the shared mutation timestamp updater after writing state so idle prompts are delayed by user/agent activity.
- HTTP mutation handlers live in `src/server.rs`; on a successful state write they should always publish the matching `BroadcastEvent`, while stdout `Event` emission is reserved for agent-relevant events such as session lifecycle and user-originated review changes.
- `POST /api/done` in `src/server.rs` builds transcripts with `build_transcript(&State)`, emits the `session.done` stdout event, then signals internal graceful shutdown; future Done/history work should preserve that ordering around any archive write.
- A rejected verdict on `/api/done` must be a total no-op — it must not build the transcript, emit `session.done`, write history, or signal internal shutdown; validation lives server-side in `validate_done_verdict` so scripted clients get the same policy as the browser modal.
- History archiving lives in `src/history.rs`; Done emits `session.done` first, then writes the transcript payload JSON to `<history_dir>/<sanitized-source-stem>/<ISO8601>.json` unless `AppState::with_no_save(true)` disables archives, and archive failures must warn to tracing/stderr without changing the `/api/done` response or shutdown.
- Browser Done completion uses `#finish-review`; without verdict options it calls `/api/done` with no body, while verdict-enabled sessions branch through the modal before `markReviewComplete()` closes the event socket, disables controls, shows `#done-banner`, and suppresses further mutations/events.
- New-thread draft mutation routes use `/api/drafts/new-thread`; payloads include `scope: "newThread"` plus `anchorStart`/`anchorEnd`, whitespace-only POST delegates to clear, and idempotent clears still emit `draft.cleared` over SSE even though draft events do not go to stdout.
- Follow-up draft mutation routes use `/api/drafts/followup`; validate `threadId` against active `State::get_threads()` before upsert/clear, payloads include `scope: "followup"` plus `threadId`, and idempotent clears still emit `draft.cleared` over SSE even though draft events do not go to stdout.
- Browser draft writes in `discuss.html` should go through `setNewThreadDraft`/`setFollowupDraft`; those helpers optimistically update local state and queue REST writes per draft key so a later clear cannot be overwritten by an older in-flight save.
- Axum dynamic routes in `src/server.rs` must use 0.8 `{id}` syntax (for example `/api/threads/{id}/replies`), not legacy `:id`.
- Child thread mutation handlers should validate against `State::get_threads()` before mutating; unknown or soft-deleted thread IDs return structured 404 JSON.
- Resolution mutation event payloads must include `threadId`; `thread.resolved` also nests the stored `resolution` object so clients can update state without rehydrating.
- Thread deletion is a soft delete for `kind = "user"` and `kind = "agent"` threads; `kind = "prepopulated"` returns structured 403 code `prepopulated_thread`, and `thread.deleted` event payloads use `{ "threadId": ... }`.
- Root `install.sh` is dual-mode and POSIX `sh` compatible: source checkout mode requires `install.sh` plus `Cargo.toml` next to each other and builds with warnings denied, while curl/download mode resolves the latest GitHub Release asset for the detected target triple before installing to `~/.discuss/bin/discuss` and symlinking `~/.local/bin/discuss`.
- Update logic lives in `src/update.rs`; installs stay explicit-only (the browser badge only checks), fail fast on non-TTY installs unless `-y/--yes` is passed, resolve the latest tag via the GitHub `/releases/latest` redirect, verify `checksums-sha256.txt` against the downloaded tarball, and only then call `self_replace::self_replace`.
- GitHub Actions CI lives in `.github/workflows/ci.yml`; keep workflow-level `RUSTFLAGS="-D warnings"` and `CARGO_INCREMENTAL="0"`, and preserve the Rust step order `fmt -> clippy --all-targets -> build --all-targets -> test`.
- GitHub Actions release packaging lives in `.github/workflows/release.yml`; publish `discuss-<tag>-<target>.tar.gz` plus `checksums-sha256.txt`, and extract release notes by matching either `## [vX.Y.Z]` or `## [X.Y.Z]` changelog headings so Keep a Changelog sections stay compatible with `v` tags.
- `CHANGELOG.md` follows Keep a Changelog headings; note that the repo's `awk '/^## \\[Unreleased\\]/,/^## \\[/' CHANGELOG.md` smoke check only proves the `## [Unreleased]` heading exists, because the end pattern matches that same line.
- Browser code-fence syntax highlighting is wired through Prism loaded from unpkg in `src/template.rs`; bump the single `PRISM_VERSION` constant to refresh and let the autoloader resolve grammars on demand. When generating markdown to review, tag every fence with a language — see `skills/discuss/SKILL.md` for the curated list and the link to Prism's full set. Diff colors must remain defined locally for both themes, including the prefix-based fallback used when Prism's diff grammar is unavailable.
- Multi-file sidebar paths are grouped by `buildFileTree`/`appendFileTree` into independently collapsible folders. Keep full paths in titles/accessible names, keep active-file ancestors open, aggregate open-thread badges into folders, and preserve the global collapsed icon rail as a flat all-files view. PR diff files expose server-backed viewed state through `/api/pr/files/{id}/viewed`; retain `{fileId, viewedAt, headSha}` in `PrReviewState`, use a non-approval eye treatment in the sidebar, and advance only to the next unviewed diff file in rendered tree order. Diff file headings retain their anchor for explicit whole-file threads but must not act as generic click targets; only the dedicated speech-bubble control opens that editor.
- Private-first PR review contracts live in `src/pr/`, with browser/agent lifecycle handlers in `src/server/pr.rs`. `discuss pr` accepts only a full public-GitHub PR URL and fails before readiness with installation guidance when `gh` is absent. `src/pr/loader.rs` invokes the user's authenticated `gh` plus read-only `git` commands directly, never receives/stores a token, verifies immutable base/head SHAs, and generates exactly one aggregate git diff using the PR command's `--unified <N>` context (default 10) before automatic import. The agent handles only local takes and requested summaries. Only an explicit OK may make `src/pr/publisher.rs` recheck the head and publish the exact confirmed grouped review/thread replies through authenticated `gh`. Include defaults stay false, destinations are server-derived/immutable, ambiguous targets remain unpublished, and a successful direct publication emits `session.done` before archive/shutdown.
- HTML prototype review uses `FileKind::Html`, serves the document at `GET /files/{id}` with CSP-meta removal plus `<base>`/inspector injection, and serves relative assets only after canonical containment checks under `/files/{id}/assets/{*path}`. Keep the static-prototype iframe sandbox at exactly `allow-scripts allow-same-origin` unless the security contract changes.
- HTML thread anchors use optional `Thread.element_anchor` with zero numeric anchors. Require `elementAnchor` only for HTML files, cap `outerHtml` server-side, include it in stdout/transcripts, and report detachment/re-attachment through SSE-only `POST /api/anchors/resolve` with an optional per-file `sourceVersion` guard; stale reports return 409 without state changes.
- Static HTML `POST /api/source {fileId?, html}` replaces the in-memory document (not the disk file), reloads its iframe, and re-resolves anchors; `threadAnchors` must be omitted or empty and Hold edits does not apply. `/api/state.fileSourceVersions` and HTML thread creation use each file's own version. `POST /api/files {path}` adds only UTF-8 HTML within fixed canonical startup HTML parent roots (including subfolders, with symlinks resolved); added files do not extend those roots, and sessions without startup HTML cannot add files. Keep Done atomic with concurrent adds and emit `file.added` on SSE and stdout.
- Live website review treats a sole HTTP/S argument as a fixed-upstream session. Bind API and proxy loopback listeners together before readiness; no-port sessions use two OS-assigned listeners, while explicit `--port N` binds the proxy exactly at `N + 1` and fails if either address collides. Report `mode: "live"`, `upstreamUrl`, and `proxyUrl`, but keep all Discuss mutations on `payload.endpoints`. Proxy HTML only: strip frame blockers/CSP meta, inject the early service-worker guard and cross-origin inspector, cap buffering, and keep non-HTML bytes streaming unchanged. Live anchors require route context, and detachment updates are route-scoped. Keep the live sandbox separate from the static contract and do not grant top navigation.
- The header version badge is fed by `GET /api/version` in `src/server/pages.rs`, which wraps the never-failing `update::version_status()` in `spawn_blocking` and caches only successful release lookups for the process lifetime; keep the endpoint browser-facing (not in `session_endpoints`) and keep the frontend copy-only — it must not trigger a server-side self-update.
