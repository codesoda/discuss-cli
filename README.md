# Discuss CLI

**Stop reviewing agent plans in the terminal.**

<img src="docs/demo.gif" alt="Discuss CLI demo showing the feature tour, a private-first PR review, and a running local-app review" width="100%">

<sub>Higher-quality video: [docs/demo.mp4](docs/demo.mp4) · recording pipeline: [docs/demo-script.md](docs/demo-script.md)</sub>

`discuss` opens Markdown, diffs, images, private-first GitHub PRs, local HTML prototypes, and running HTTP/S websites in your browser. It adds anchored, PR-style threads to each one. Your Codex or Claude Code session reads your comments and replies in the margins. Same terminal session, no copy-paste.

Anchored. Threaded. Bidirectional. No cloud.

## Why?

Engineers share most non-code work as markdown: PRDs, design docs, RFCs, post-mortems. Review tools assume the thing under review is a diff. So docs get pasted into chat windows or marked up where no agent can read them.

`discuss` makes the doc itself the workspace:

- **Inline anchored threads** — click any paragraph, drop a comment, get a threaded response.
- **Multi-file sessions** — `discuss a.md b.md c.md` reviews several files in one session with a file sidebar.
- **Image review** — `discuss mockup.png` renders the image. Drop numbered pins to anchor threads to coordinates.
- **First-class diff review** — `discuss diff` opens the staged git diff with per-hunk syntax highlighting and line-anchored threads. It combines with the file list: `discuss plan.md diff HEAD~1..HEAD`.
- **HTML prototype review** — `discuss prototype.html` renders the local prototype and its relative assets in a sandboxed iframe. Clicking an element anchors a thread to it with resilient selector fallbacks; Interact mode hands clicks back to the prototype. Push saved changes into the open session or add another HTML file for comparison.
- **Live website review** — `discuss http://localhost:3000` proxies a running app through a second loopback origin, preserving root assets, app APIs, WebSockets, and SPA routes while injecting the element inspector.
- **Rich rendering** — Prism highlights tagged code fences (e.g. ` ```rust `, ` ```diff-typescript `). ` ```mermaid ` fences render as diagrams. YAML frontmatter renders as a collapsed, threadable block. See [Prism's supported languages](https://prismjs.com/#supported-languages).
- **Takes vs replies** — the agent posts *takes* (its view), humans post *replies*. The UI renders them distinctly so you can tell who said what.
- **Agent pre-annotations** — an agent that edited the doc can open `kind: "agent"` threads before you start reading. Each one marks a change and explains it.
- **Live source updates** — the agent can push new markdown or static HTML into a running session via `POST /api/source`. Markdown threads re-anchor; HTML element threads re-resolve without a restart.
- **Bidirectional** — the browser writes through a local REST API. The agent reads stdout events and writes back through the same API.
- **Navigation and themes** — a thread summary popover lists all threads and jumps to any of them. The header shows agent status in place of draft/open counts, then restores the counts when activity ends. Unanswered comments show “Waiting for agent”; “Agent thinking” and “Agent replying” appear only when the agent reports those states. Open thread panels have ‹ / › prev/next buttons. The UI supports light, dark, and system themes.
- **No review cloud.** One Rust binary, loopback-only local servers, one browser tab.

## Install

### Pre-built binary (`curl | sh`)

```sh
curl -sSL https://raw.githubusercontent.com/codesoda/discuss-cli/main/install.sh | sh
```

The installer downloads the latest platform release from GitHub. It installs the binary to `~/.discuss/bin/` and symlinks `~/.local/bin/discuss`. It fetches the `/discuss` skill files into `~/.discuss/skills/discuss/`. It links them into every agent root present: `~/.claude/skills/`, `~/.codex/skills/`, `~/.agents/skills/`. Supported Unix targets are macOS arm64, macOS x86_64, and Linux x86_64.

### Windows PowerShell

```powershell
irm https://raw.githubusercontent.com/codesoda/discuss-cli/main/install.ps1 | iex
```

The script downloads and verifies the latest Windows x86_64 release. It installs `discuss.exe` under `$HOME\.discuss\bin`. It adds a command wrapper under `$HOME\.local\bin` and updates the user PATH. Open a new terminal after installation.

### From a clone

```sh
git clone https://github.com/codesoda/discuss-cli.git
cd discuss-cli
./install.sh --from-source
```

Same outcome as the curl path. `--from-source` is optional inside a clone (plain `./install.sh` auto-detects it) but fails fast if run elsewhere. This path builds the binary from source with `cargo build --release`. It links the skill directly out of the clone, so `git pull` updates it.

### Staying current

Run `discuss update --check` to check for a newer release. Run `discuss update -y` to install it without a prompt. The browser header also shows a version badge. When a newer release exists, open the badge to see the release notes for every version since the one currently running and copy `discuss update -y`.

## Quick Start

### With an agent (the main use case)

In Claude Code, Codex, or any agent with the `/discuss` skill, just ask:

> Can you discuss ./plan.md with me?

The agent invokes the skill. If `discuss` isn't on your PATH yet, the agent prompts before it runs the installer:

> `discuss` isn't on your PATH. Install it now? (runs `curl -sSL https://raw.githubusercontent.com/codesoda/discuss-cli/main/install.sh | sh`)

Confirm the prompt. The installer bootstraps in the background. The server binds an OS-assigned loopback port. Your browser opens at the reported address. The agent starts streaming events. Drop an inline thread anywhere and the agent replies with a take.

### Without an agent

```sh
discuss ./plan.md
```

The browser opens at the address printed on stderr as `review UI/API: http://127.0.0.1:<port>`. You get the full review UI — inline threads, replies, resolution — without any agent participation. Useful for solo review.

First time here? `discuss demo` starts three self-contained scenarios from one command. Use the dropdown in the separate Demo mode bar above the header to move between **Feature tour** (the existing six-file gallery), **Example PR** (a realistic synthetic private-first review with nested diffs, imported discussion, Viewed progression, editable Finish Review, and exact GFM confirmation), and **Local app** (a bundled running SPA inspected through the production live proxy). The Demo agent replies with deterministic canned takes.

Everything runs in-process on distinct loopback origins. Demo mode never invokes `gh`, a publisher, or an LLM; it never writes history; and it needs no GitHub login, app process, JavaScript runtime, or public network. Synthetic identities, links, destinations, and the local publication simulation are labelled as demo data. With `--port N`, the launcher reserves `N` through `N + 4`; without it, the OS assigns all five listeners.

### Review controls

The gear beside Discuss opens Settings for appearance (System, Light, or Dark), **Collapsible sections** under Document display, and **Review changes before applying**. Collapsible sections shows expand/collapse controls beside Markdown headings; the setting persists across sessions (outside demo mode). Review changes before applying holds agent document changes for your approval; it does not change how you edit text yourself.

The content pane's mode menu shows **Comment / Edit** for Markdown and **Comment / Interact** for prototypes and live apps. Open it by hover, click, or keyboard. **Request rewrite…** appears below the Markdown modes and sends a document-scoped request to the connected agent; proposed rewrites still need your approval. Images and diffs do not show irrelevant mode choices.

For one Markdown correction, use the pencil beside a block (available on hover or keyboard focus). For several corrections, select Edit mode. **Expand all threads / Collapse all threads** lives at the top of the resolved-count dropdown, above its thread list.

### Piping markdown via stdin

`discuss` reads from stdin when given `-` explicitly. It also auto-detects a non-TTY stdin when you give no file argument. Use this for ad-hoc review of generated markdown without a temp file:

```sh
git diff --cached | render-as-markdown | discuss -
echo "# Quick note\n\nReview this." | discuss
```

In stdin mode, `session.started` reports `source_file: "<stdin>"`. History archives land under `<history-dir>/unnamed/<timestamp>.json` because there is no source path. Bare `discuss` in an interactive terminal prints help and exits 2.

### Reviewing multiple files

```sh
discuss plan.md design.md notes.md
```

All files open in one session with a left sidebar for switching. Repository-relative paths are grouped into an expandable folder tree; each folder can be collapsed independently, and selecting a file automatically reopens its ancestors. Threads, drafts, and resolutions are scoped per file. File and folder badges show open-thread counts so you miss nothing. The compact collapsed rail remains a flat icon view. The transcript groups threads by file in CLI order. Duplicate paths fail loudly. `-` (stdin) can appear once anywhere in the list. History archives for multi-file sessions land under `<history-dir>/multi-<N>-files/`.

`.diff` / `.patch` files in the list render as diff review sections automatically.

### Reviewing an image

```sh
discuss mockup.png
discuss plan.md mockup.png
```

PNG, JPEG, GIF, WebP, and SVG files render through an `<img>` element. Click the image to drop a numbered pin and open a thread, or select a rectangular region to discuss an area. Image threads carry `imageAnchor: {xPct, yPct}` for a point, or `imageAnchor: {xPct, yPct, xEndPct, yEndPct}` for a region. Coordinates are basis points (`4200` = 42.00%); region start is the top-left and end is the bottom-right. Both end coordinates are required for a region, must be greater than the start coordinates, and all coordinates must be between 0 and 10000. Old point anchors keep their meaning. Both forms use the pin number in `anchorStart`/`anchorEnd`. The thread `breadcrumb` reads `pin N at X%,Y%` for a point and `region N from X%,Y% to X%,Y%` for a region. Images mix freely with markdown and diff files in one session.

Drag in any direction to select a region; its numbered marker appears at the top-right. To select with the keyboard, focus the image and press **R**, move with arrow keys, press **Enter** to set the first corner, then move to the opposite corner and press **Enter** again. **Escape** cancels selection. The selected area remains visible while you write the comment.

Two limits apply in this first version. `POST /api/source` is not supported for image files. Unsent pin text is local-only and is lost on reload.

### Reviewing an HTML prototype

```sh
discuss ./prototype.html
```

The prototype runs in a same-origin iframe sandboxed with `allow-scripts allow-same-origin`. Commenting is the default: hover to outline an element, then click it to open a thread. To drive the prototype itself — walk a flow, press its buttons — click **Interact** (or press `I`); press it again to return to commenting. Saved threads render as numbered in-frame markers. Opening a thread scrolls the prototype back to its element. Selectors use stable ids and data attributes when available. Structural fallbacks come next, then text similarity as a final reattachment fallback.

Relative CSS, JavaScript, images, and fonts resolve from the original HTML file's directory. Asset paths are canonicalized and cannot escape that directory. Root-absolute URLs such as `/img/logo.png` are not rewritten; use relative URLs. Served copies have CSP meta tags removed so the injected inspector can run. Closed shadow-root internals cannot be selected in v1; anchor the host instead. Live file watching is not included.

To iterate without restarting, save the new HTML to disk first, then push the same contents into the running session. `POST /api/source` updates the served HTML in memory only; it does not write the file. The iframe reloads in place. Threads on missing elements appear detached and reattach when those elements return. Hold edits does not apply to HTML.

```sh
jq -Rs '{fileId: "f-1", html: .}' prototype.html | \
  curl -s -X POST "$API_BASE/api/source" -H 'Content-Type: application/json' -d @-
```

To compare versions instead, save another `.html` or `.htm` file beside the original (or in a subfolder), then add it to the sidebar with `POST /api/files {path}`. The file must be UTF-8 and at most 16 MiB; symlinks must resolve within a startup HTML file's directory. A session started without an HTML file cannot add one. Live, PR, and offline demo sessions cannot add files. Once there is a second file, supply `fileId` on requests that previously allowed it to be omitted.

See [`examples/prototype.html`](examples/prototype.html) for a small fixture.

### Reviewing a live website

```sh
discuss http://localhost:3000
discuss https://example.test/path
```

A sole HTTP/S URL starts two loopback-only listeners: the Discuss UI/API and a fixed-upstream reverse proxy loaded by the iframe. The second origin prevents the app's `/`, `/api/*`, root-absolute assets, and WebSockets from colliding with Discuss routes. HTML responses have frame-blocking CSP/X-Frame-Options removed and receive an early service-worker guard plus the inspector; non-HTML bytes pass through unchanged. Same-upstream redirects stay proxied, while cross-origin redirects require an explicit choice. SPA routes are shown above the iframe and stored on element anchors.

The live iframe permits scripts, same-origin app behavior, forms, modals, popups, and downloads, but cannot navigate the top-level Discuss tab. This is intended for local development apps and public pages, not arbitrary production compatibility. Upstream cookies do not implicitly carry to the loopback proxy; v1 has no `--cookie` or `--cookie-file` flags, browser-profile import, transparent SSO, or anti-bot bypass.

`session.started` reports `mode: "live"`, the unchanged `upstreamUrl`, the actual `proxyUrl`, and the API `endpoints` map. Agents must use the reported API endpoints for all Discuss mutations—never `proxyUrl`, which is only the iframe's fixed-upstream website origin. With no `--port`, both listeners use independent OS-assigned ports. With explicit `--port N`, the API binds exactly to `N` and the proxy to `N + 1`; either collision fails before readiness.

### Reviewing from another device

```sh
discuss --share plan.md
discuss --share diff
```

`--share` gives the session a public link, such as `https://x7km2p9qr4tn.dis.run`, so you can review from a phone or another computer while `discuss` runs on a machine with no screen. `discuss` dials out to the relay at `dis.run` and keeps one connection open. It opens no inbound port, and it does not open a browser on the machine that runs it.

Anyone who has the link can read the review, comment, reply, resolve, and finish it. They can also download each file with **Download file**. The download is the complete source, including content the page does not show, such as Markdown comments. The link stops working when the review is done. Treat it like a password and share it only with people you trust.

**The session passes through `dis.run`.** The connection uses HTTPS, but the content is not end-to-end encrypted, so do not share a document you would not send through a third-party service. Each shared run prints one line on stderr with the link, the relay, and the setting that turned sharing on.

A remote browser cannot change the machine that shares the session. Block editing, **Request rewrite…**, voice notes, and **Review changes before applying** are off in a shared session, so agent edits apply at once. Theme and layout changes last until the session ends and are not saved.

Sharing works for Markdown, diff, and image reviews. `--share` with an HTML prototype, a live website, `discuss pr`, or `discuss demo` exits 2.

To share every review from one machine, run `discuss config set share true` on that machine. Check the effective setting with `discuss config`. Session kinds that cannot be shared then run locally with a warning. `--no-share` keeps one run local. If the relay cannot be reached, a shared run exits 1 before it starts.

`session.started` adds `publicUrl` for a shared session. Agents keep using `url`, `apiBaseUrl`, and `endpoints`, which stay on loopback.

### Reviewing a git diff

```sh
discuss diff                    # staged (git diff --cached)
discuss diff --unstaged         # working tree
discuss diff HEAD~3..HEAD       # arbitrary range
discuss diff main...feature     # branch comparison
discuss plan.md diff            # plan + staged diff in one session
```

Each changed file gets its own entry in the expandable folder tree. Each hunk renders as a fenced `diff-<lang>` block with GitHub-like file-header, hunk, addition, deletion, and context colors. A local prefix-based fallback preserves diff coloring when Prism's language grammar is unavailable. Line-anchored threads land directly on added or removed lines. Threads on code blocks carry a `lineRange {start, end}` field. `session.started` gains `mode` (`markdown` / `diff` / `mixed`) and `git_args` so agents know what they are reviewing.

Diff output is capped at 5 MB to keep the browser responsive. Override with `--max-diff-bytes <N>` (0 disables), `max_diff_bytes` in `discuss.config.toml`, or `DISCUSS_MAX_DIFF_BYTES`.

### Reviewing a GitHub pull request privately

```sh
discuss pr https://github.com/acme/project/pull/123
# Optional: reduce or expand unchanged hunk context
# discuss pr https://github.com/acme/project/pull/123 --unified 4
```

PR mode accepts a full `https://github.com/OWNER/REPO/pull/NUMBER` URL only. It requires the [GitHub CLI](https://cli.github.com/) to be installed and authenticated with `gh auth login --hostname github.com`; when `gh` is missing, Discuss exits before starting a server and prints installation commands for macOS, Windows, and Linux. Discuss invokes `gh` directly for read-only GitHub access without requesting, storing, or receiving its token. It loads PR metadata and all existing discussion in parallel, uses `gh repo clone` plus the immutable PR ref in a temporary filtered clone, and generates one aggregate git diff exactly once. Diff hunks include ten unchanged lines by default; override that with `--unified <N>` (including `--unified 0` for no unchanged context). The resulting GFM overview and one diff file per changed path are imported automatically before review begins.

The overview distinguishes issue comments, review summaries, and review threads while preserving authors, timestamps, IDs, and GitHub links. Resolvable inline review discussion is also anchored on its diff. Every textual hunk uses the configured unchanged context; binary and mode-only files remain visible but unanchorable.

Everything created during review stays local by default. Diff file headers include the file's green addition and red deletion totals, are not generic thread click targets, and use a dedicated speech-bubble control for explicit whole-file local comments. Each changed-file header also includes a **Viewed** checkbox; marking it records the server timestamp and current immutable PR head SHA, shows an eye-style viewed indicator in the file tree (not an approval checkmark), and advances to the next unviewed changed file. Viewed progress survives reloads and is included in the final local transcript.

**Finish review** opens a PR-specific editor with Approve, Request changes, and Comment only actions; an editable agent-generated summary; and explicit include controls (off by default) for local responses. A second, text-first GFM screen shows the exact selected destinations and text. Only **OK** authorizes Discuss to recheck the PR head and publish through the authenticated `gh` CLI. New inline comments are grouped into one GitHub review wherever possible, while replies target only confidently resolved existing review threads. Unanchorable, binary, outdated, or ambiguous items remain unpublished with a reason. Failures preserve the draft for retry; success makes the session read-only. Standalone PR comments are intentionally out of scope.

`--verdict-options`, extra file arguments, shortened PR references, GitHub Enterprise URLs, and separate OAuth/token configuration are not supported in PR mode. To try this workflow without `gh`, authentication, or a real repository, run `discuss demo` and choose **Example PR**; its OK action is a local simulation that cannot call the real publisher.

## CLI

| Command | Description |
|---------|-------------|
| `discuss <file>...` | Open one or more files (markdown, `.diff`/`.patch`, images, `.html`/`.htm`) in a browser review session |
| `discuss <http-or-https-url>` | Review one running website through a fixed-upstream loopback proxy |
| `discuss -` | Read markdown from stdin explicitly (once, anywhere in the file list) |
| `<cmd> \| discuss` | Auto-detected stdin (non-TTY) — same as `discuss -` |
| `discuss diff [args]` | Review a git diff (staged by default; `--unstaged` or range/commit args) |
| `discuss <file>... diff [args]` | Review files and a git diff together in one session |
| `discuss pr <full-github-pr-url>` | Load a private-first GitHub PR review automatically through authenticated `gh`; publication remains confirmation-gated |
| `discuss demo` | One self-contained launch with Feature tour, synthetic Example PR, and bundled Local app scenarios plus a canned Demo agent (top-level flags go first: `discuss --no-open demo`) |
| `discuss update` | Check for a newer release and confirm interactively before installing |
| `discuss update --check` | Check GitHub for a newer release (check only) |
| `discuss update -y` | Download the latest release, verify checksum, self-replace |

### Flags

| Flag | Default | Description |
|------|---------|-------------|
| `--port <N>` | OS-assigned | Bind this exact nonzero port; fail if occupied. Live review also uses `N + 1`; demo reserves `N` through `N + 4`. Without it, the OS assigns loopback ports. |
| `--no-open` | off | Don't auto-launch the browser |
| `--history-dir <path>` | `~/.discuss/history` | Where transcripts get written |
| `--no-save` | off | Don't persist transcripts |
| `--share` | off | Give the session a public link through the relay, for review from another device. Markdown, diff, and image reviews only |
| `--no-share` | off | Keep this run local, even when the config turns sharing on |
| `--max-diff-bytes <N>` | `5242880` | (diff mode) Diff size cap; `0` disables |
| `--unified <N>` | `10` | (`pr` subcommand) Unchanged context lines around each diff hunk |
| `--verdict-options <SPEC>` | off | Offer finish-review choices; SPEC is `id[:label][:style][!]` separated by `\|`, e.g. `approved:Approve\|declined:Decline:negative!` |
| `--verdict-prompt <TEXT>` | default prompt | Custom prompt text shown above verdict options; without `--verdict-options` it only warns on stderr |

Verdict spec rules:

- Verdict flags are global. Put them before the `diff` subcommand.
- Shell-quote specs that contain `|` or `!`. Use single quotes: `|` is a pipe, and `!` can trigger history expansion in double quotes.
- IDs use `[a-z0-9_-]+`. Labels default from title-cased IDs. Style defaults to `neutral`.
- A trailing `!` requires feedback for that option.
- A spec needs at least 2 options, unique IDs, and case-insensitively unique labels.
- Invalid specs exit 2.

Example:

```sh
discuss --verdict-options 'approved:Approve|declined:Decline:negative!' plan.md
```

### Configuration

Config layers, lowest to highest precedence: defaults, `~/.discuss/discuss.config.toml`, project-local `discuss.config.toml`, environment variables, CLI flags.

#### See and change settings

`discuss help` lists common tasks. Run `discuss config` to see all ten settings, their effective values and sources, overridden layers, and config file status. It still prints the report and exits 2 if a layer is broken or a setting would stop a review from starting.

```sh
discuss config set share true           # save to ~/.discuss/discuss.config.toml
discuss config set --project port 4000  # save to ./discuss.config.toml
discuss config unset share              # remove one saved key
discuss config set transcription_command '["whisper", "{filepath}"]'
```

`set` validates before writing and preserves other settings and comments. `unset` leaves the file in place, even when the key is absent. `--project` edits the current directory's config; it applies to everyone there and may be committed. Project settings and environment variables can override a user setting. Flags such as `--no-share` override it for one run. `transcription_command` is shown as `<redacted>`; use a full path for `history_dir`, because discuss does not expand `~`.

| Env var | Config key | Purpose |
|---------|------------|---------|
| `DISCUSS_PORT` | `port` | Fixed server port |
| `DISCUSS_AUTO_OPEN` | `auto_open` | Auto-launch the browser |
| `DISCUSS_IDLE_TIMEOUT_SECS` | `idle_timeout_secs` | Idle seconds before `prompt.suggest_done` (default 600) |
| `DISCUSS_HISTORY_DIR` | `history_dir` | Transcript directory |
| `DISCUSS_NO_SAVE` | `no_save` | Skip transcript persistence |
| `DISCUSS_LOG` | `log_level` | Log level |
| `DISCUSS_MAX_DIFF_BYTES` | `max_diff_bytes` | Diff size cap |
| `DISCUSS_SHARE` | `share` | Share every review through the relay (`true` or `false`, default `false`) |
| `DISCUSS_RELAY_URL` | `relay_url` | Relay base URL (default `https://dis.run`). Must be `https`, except for a relay on this machine |
| — | `transcription_command` | Voice-note command as a TOML array of strings; shown as `<redacted>` in config output |

### Exit codes

| Code | Meaning |
|------|---------|
| 0 | Clean exit (Done, or update completed) |
| 1 | Generic failure (file not found, render error, etc.) |
| 2 | Configuration / parse error |
| 3 | Port already in use (or other server bind failure) |
| 5 | Interrupted (Ctrl+C) |

An LLM-oriented reference lives at [`llms.txt`](llms.txt).

## HTTP API

Agents should use the exact URLs in `session.started.payload.endpoints` rather than infer a port. This table lists the agent-facing routes. Browser-internal routes (event socket, drafts, bundled assets) are omitted.

| Method | Path | Purpose |
|--------|------|---------|
| `GET` | `/api/state` | Current snapshot: threads, replies, takes, drafts, files, verdictConfig, sourceVersion, fileSourceVersions (per-file source versions) |
| `GET` | `/api/events` | SSE event stream |
| `GET` | `/api/version` | Cached, non-fatal update check with release notes for every newer stable GitHub release |
| `GET` | `/api/files/{fileId}/raw` | Raw bytes for an image file |
| `GET` | `/api/files/{fileId}/download` | The file's current content as a download under its own name; the page's **Download file** button uses it |
| `GET` | `/files/{fileId}` | Served HTML prototype with inspector/base injection |
| `GET` | `/files/{fileId}/assets/{*path}` | Sandboxed relative prototype asset |
| `POST` | `/api/anchors/resolve` | Report detached HTML element anchors; optional `sourceVersion` rejects stale reports with `409 stale_source_version` |
| `GET` | `/api/files/{fileId}/blocks` | Server's commentable-block segmentation (`index`, `snippet`, `breadcrumb`, `sourceVersion`) for computing anchors |
| `POST` | `/api/threads` | Create a thread. `fileId` is required when several files are loaded. Image threads add `imageAnchor`; HTML threads add `elementAnchor`; code-block threads may add `lineRange`. Optional `kind: "agent"` stores `text` as the opening take. Optional `sourceVersion` returns `409 stale_source_version` when the document changed. |
| `POST` | `/api/threads/{id}/replies` | Add a **human** reply |
| `POST` | `/api/threads/{id}/takes` | Add an **agent** take |
| `POST` | `/api/threads/{id}/resolve` | Resolve a thread; optional `{decision}` body |
| `POST` | `/api/threads/{id}/unresolve` | Unresolve |
| `POST` | `/api/source` | Push Markdown `{markdown, fileId?, threadAnchors}` with strict active-thread coverage, or static HTML `{html, fileId?, threadAnchors?}` with anchors omitted or `[]`. HTML updates stay in memory, ignore Hold edits, and emit `source.updated` with `kind: "html"` and no `markdown`. 16 MiB body limit. Images and live sessions are rejected. |
| `POST` | `/api/files` | Add a contained HTML file from disk with `{path}`; returns `201 {file: {id, path, kind}}`. Duplicate paths return `409 duplicate_file`; missing paths return 404. |
| `POST` | `/api/pr/import` | PR mode only: internal/compatibility bearer-protected schema-v1 import endpoint; normal imports are automatic |
| `POST` | `/api/pr/summary` | PR mode only: bearer-protected callback for the requested AI review summary |
| `POST` | `/api/pr/publication-result` | PR mode only: internal/compatibility callback for applying a GitHub publication result |
| `POST` | `/api/done` | Finish a non-PR review; requires a verdict body when verdict options are configured |
| `DELETE` | `/api/threads/{id}` | Soft-delete (`kind = "user"` or `"agent"`; `"prepopulated"` is 403) |

## Stdout events

One newline-delimited JSON object per line. The `/discuss` skill consumes them via a monitor-type tool; any line-reader works.

| Kind | When | Payload notes |
|------|------|---------------|
| `session.started` | Server bound and listening | `{url, apiBaseUrl, publicUrl?, proxyUrl?, upstreamUrl?, endpoints, agentInstructions, mode, source_file, files_count, started_at, git_args?, unified?}`. `endpoints` contains `state`, `events`, `createThread`, `addTakeTemplate`, `threadActivityTemplate`, `resolveTemplate`, `unresolveTemplate` (each with literal `{threadId}`), `blocksTemplate` (literal `{fileId}`), and `done`. Live sessions include `proxyUrl`/`upstreamUrl`. Shared sessions include `publicUrl`, the link for the human; every other URL stays on loopback. PR sessions include `prUrl`, `prImportMode: "automatic"`, a one-session bearer secret for summary callbacks, and compatibility import/publication-result endpoints. |
| `thread.created` | A thread was created | `{id, fileId, kind, anchorStart, anchorEnd, imageAnchor?, elementAnchor?, snippet, text, breadcrumb, createdAt}`. Live `elementAnchor` values include `route` and `accessibleName`. User threads have `u-N` ids. Agent pre-annotations echo here too, with `kind: "agent"` and `a-N` ids; agents should ignore their own echoes. |
| `reply.added` | Human posted a reply | `{id, threadId, text, createdAt}` |
| `thread.resolved` / `thread.unresolved` | Resolution toggled | Resolve includes `resolution: {decision, resolvedAt, resolvedBy?}`. Attribution is caller-declared, not authenticated; omitted `resolvedBy` means unspecified (including legacy callers), not user-resolved. |
| `thread.deleted` | Soft-delete | `{threadId}` |
| `source.updated` | A source update was applied | `{fileId, kind?, renderedHtml, threadAnchors, orphanedThreadIds, sourceVersion, markdown?}`; HTML has `kind: "html"` and omits `markdown` |
| `file.added` | An HTML file was added | `{file: {id, path, kind}}` on stdout and SSE |
| `prompt.suggest_done` | Idle timeout elapsed (`idle_timeout_secs`, default 600) with no review page event stream open; suppressed while one is open and emitted once per quiet stretch | Includes `idle_for_secs` |
| `pr.imported` | Discuss's automatic `gh` import is installed | Concrete overview/changed-file IDs, seeded imported-thread IDs, warnings, and anchoring/publication reminders |
| `pr.summary.requested` | PR reviewer opens Finish review | Agent generates the editable summary and calls the supplied protected callback |
| `pr.publish.requested` | Compatibility/test publication mode only | Exact grouped-review and existing-thread reply operations; normal CLI PR sessions publish directly through `gh` after OK |
| `session.done` | Final transcript payload | Includes optional `verdict` for generic sessions or PR draft/publication metadata for a successfully published PR review |

Draft keystrokes and agent takes broadcast via SSE only — they never surface on stdout.

## Agent integration

The skill lives at [`skills/discuss/SKILL.md`](skills/discuss/SKILL.md) and targets:

- **Claude Code** — `~/.claude/skills/discuss`
- **Codex** — `~/.codex/skills/discuss`
- **Cline / Warp / anything respecting `~/.agents/skills/`**

What the skill handles:

- Launching `discuss <file>` as a background task
- Streaming stdout events via the agent's monitor-type tool, or via the polling fallback ([`skills/discuss/poller.sh`](skills/discuss/poller.sh)) when no such tool exists
- Posting takes in response to user-opened threads
- Pre-annotating agent-edited documents with `kind: "agent"` threads
- Pushing regenerated markdown or saved static HTML via `POST /api/source`, or adding HTML via `POST /api/files`
- Self-bootstrapping the binary if it isn't installed

## License

MIT
