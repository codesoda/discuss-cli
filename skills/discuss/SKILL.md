---
name: discuss
description: Launch the discuss CLI on markdown, diff, image, HTML prototypes, a live HTTP/S website, or a private-first GitHub PR review (or piped markdown) through a monitor-type background tool, stream its event log, and participate by posting takes and handling PR import/publication events.
allowed-tools: Bash, Monitor, TaskStop, monitor_start, monitor_stop, Read, ToolSearch
---

# discuss — Interactive review session

Open markdown, diffs, images, HTML prototypes, a running HTTP/S website, or a private-first GitHub PR in `discuss`, watch the user drop comments and replies, and respond with *takes* — the agent's view on each question or thread. Takes are semantically distinct from replies: the human types replies in the browser; the agent posts takes via the API.

The source can be a file on disk, a sole HTTP/S URL, or markdown piped in on stdin (e.g. an ad-hoc summary of a staged diff that the agent generates and pipes straight into discuss without writing to disk).

## Arguments

- `$ARGUMENTS` — A path (or paths) to Markdown, diff, image, or HTML prototype files; one `http://` or `https://` URL for live website review; OR Markdown content to review without writing it to disk. If missing and the user has not described the content, ask which file/content and stop. A sole URL must be passed unchanged to `discuss`—never resolve it as a local path or download it first.

### Stdin mode

When you have markdown content already in hand (e.g. a generated summary of staged changes) and don't need it on disk, pipe it in instead of writing a temp file:

- `discuss -` reads markdown from stdin explicitly.
- `<some-command> | discuss` also reads stdin (auto-detected when no file arg is given and stdin is not a TTY).

In stdin mode, the `session.started` event reports `source_file: "<stdin>"` and history archives are written under `.../unnamed/` since there is no source path to derive a folder name from.

### Multi-file mode

Pass several paths to review them together in one session with a file sidebar:

```
discuss plan.md design.md notes.md
```

- Files are identified by `fileId` (`f-1`, `f-2`, … in CLI order). `/api/state` includes a `files` array (`{id, path, kind}`).
- Every `thread.created` payload carries a `fileId`. When you create threads or push source updates after a second file is loaded (including via `POST /api/files`), `fileId` is **required** — omitting it returns `400 missing_file_id`.
- Anchor indices are per-file (1-based commentable blocks within that file's document).
- `session.started` gains `files_count`, and `source_file` becomes `multi-<N>-files`.

### Image review mode

Pass an image path directly, alone or mixed with text files:

```
discuss mockup.png
discuss plan.md mockup.png
```

PNG, JPEG, GIF, WebP, and SVG files render through an `<img>` element. The reviewer clicks for a point or drags a rectangular region. Image threads carry `imageAnchor: {xPct, yPct}` for a point or `{xPct, yPct, xEndPct, yEndPct}` for a region, in basis points (`4200` = 42.00%). Region coordinates run from top-left to bottom-right; inspect the entire selected region, not just its corner. Both forms use the pin number in `anchorStart`/`anchorEnd`. On `thread.created`, resolve the image from the event's `fileId` using the `files` array returned by `endpoints.state`, inspect the pinned region at those percentage coordinates, and post takes through the substituted `endpoints.addTakeTemplate` URL. `POST /api/source` is not supported for image files. Unsubmitted pin text is local-only and is lost on reload in this first version.

### Diff review mode

**Prefer `discuss diff` over generating a markdown wrapper of a git diff.** It skips the summarize-and-fence round trip entirely — the binary runs `git diff`, splits it per file, and renders each hunk as a `diff-<lang>` block with line-anchored threads working out of the box:

```
discuss diff                  # staged (git diff --cached)
discuss diff --unstaged       # working tree
discuss diff HEAD~3..HEAD     # arbitrary range forwarded to git diff
discuss plan.md diff          # markdown file(s) + diff in one session
```

- `session.started` gains `mode` (`"markdown"` / `"diff"` / `"mixed"`) and `git_args` so you know what's under review.
- Each changed file is its own sidebar entry with its own `fileId`; per-file prose is optional — post takes on file threads when intent needs explaining, stay silent on mechanical changes.
- Diff output is capped at 5 MB (`--max-diff-bytes` / `DISCUSS_MAX_DIFF_BYTES` / `max_diff_bytes` config to override; `0` disables).

### Private-first GitHub PR mode

Pass exactly one full public-GitHub PR URL to the `pr` subcommand:

```
discuss pr https://github.com/OWNER/REPO/pull/NUMBER
```

Do not shorten this to `OWNER/REPO#NUMBER`, add query/fragment text, combine it with file arguments, or add `--verdict-options`. The optional PR flag `--unified <N>` controls unchanged diff context and defaults to 10. PR mode requires the GitHub CLI to be installed and authenticated. Discuss exits before readiness with installation guidance when `gh` is absent; it never asks for, receives, or stores a token.

Discuss performs the read-only import itself by shelling directly to authenticated `gh` and `git`. On `session.started` with `mode: "pr"`:

1. Retain the exact `prUrl`, `prSessionSecret`, protected PR callback URLs, and `agentInstructions`. Never print or persist the secret. `prImportMode` is `"automatic"`; do not fetch the PR, clone it, build an import bundle, or call `/api/pr/import`.
2. Wait for `pr.imported`, then retain its concrete overview/diff file IDs. Continue the ordinary take loop for local `thread.created` and `reply.added` events. Everything remains private, including your takes.
3. On `pr.summary.requested`, generate only the requested editable review summary from the supplied local conversations and POST it to the event's callback with the bearer secret. Do not select items or destinations for the reviewer.
4. Ignore edit, preview, cancel, Go back, and publication UI operations; they require no agent action. Only the reviewer's **OK** authorizes Discuss itself to recheck the PR head and publish the exact confirmed grouped review/thread replies through `gh`.
5. Never call GitHub or the publication-result callback yourself. Continue handling local discussion and requested summaries until `session.done`.

The browser's include controls default off. Binary/no-hunk/outdated/ambiguous items stay unpublished with a reason. Standalone issue/PR comments are deliberately out of scope; use the provided GitHub links as the escape hatch.

### HTML prototype mode

Pass `.html` or `.htm` files directly:

```
discuss prototype.html
```

The browser renders each prototype in a sandboxed iframe; clicking an element comments on it by default, and an **Interact** toggle hands clicks to the prototype instead. HTML `thread.created` events carry `elementAnchor` with `selector`, ordered `fallbacks`, `tag`, optional `textDigest`, and a truncated `outerHtml` snippet. Use `breadcrumb` and `snippet` for readable context; inspect `outerHtml` when the visual element is ambiguous. Agent takes still use `POST /api/threads/{id}/takes`.

Prototype-relative assets are served from the original HTML file's directory. Root-absolute URLs are not rewritten. To iterate, save the new HTML on disk first, then push the same contents with `POST /api/source {fileId?, html}`. The push changes the running session in memory only; it does not write to disk. The iframe reloads in place and element threads re-resolve: missing elements appear detached and reattach if restored. Hold edits does not apply. Live sessions and image files cannot use this endpoint; live file watching is not supported.

```bash
jq -Rs '{fileId: "f-1", html: .}' prototype.html | \
  curl -s -X POST "$API_BASE/api/source" -H 'Content-Type: application/json' -d @-
```

To compare versions side by side instead, save `prototype-v3.html` alongside the original (or in a subfolder) and add it to the open session:

```bash
jq -n --arg path "$PWD/prototype-v3.html" '{path: $path}' | \
  curl -s -X POST "$API_BASE/api/files" -H 'Content-Type: application/json' -d @-
```

`POST /api/files` accepts only UTF-8 `.html`/`.htm` files up to 16 MiB under the canonical startup HTML directories; symlinks must resolve inside one of those roots. It returns `201 {file: {id, path, kind}}` and emits `file.added {file}` on SSE and stdout. A duplicate returns `409 duplicate_file`; a missing file returns 404. A session started without an HTML file cannot add one; live, PR, and offline demo sessions cannot add files. Once a second file exists, pass `fileId` to routes that allowed it to be omitted for a single file.

### Live website mode

Pass exactly one HTTP/S URL to review a running application:

```
discuss http://localhost:3000
discuss https://example.test/path
```

Discuss starts two loopback-only origins: the review UI/API and a fixed-upstream website proxy. The iframe always loads `session.started.payload.proxyUrl`, never the upstream directly. The proxy owns `/`, `/api/*`, root-absolute assets, and WebSocket upgrades for the configured upstream, injects the inspector into HTML only, and is not an arbitrary network proxy.

Retain `mode: "live"`, `upstreamUrl`, `proxyUrl`, `apiBaseUrl`, and the complete reported `endpoints` map from `session.started`. **Never call `proxyUrl` for Discuss state or mutations.** Continue using `endpoints.state`, `endpoints.events`, `endpoints.createThread`, substituted `endpoints.addTakeTemplate`, substituted `endpoints.threadActivityTemplate`, and `endpoints.done`. Live `thread.created` events include route-scoped `elementAnchor` context: use `route`, `selector`, `accessibleName`, and `outerHtml`, plus `breadcrumb` and `snippet`, when forming a take.

The live iframe sandbox permits scripts, same-origin app behavior, forms, modals, popups, and downloads, but not top-level navigation; the separate proxy origin remains the trust boundary. Cross-origin redirects are blocked in-frame and require an explicit reviewer choice.

Authentication is intentionally limited in v1. Upstream browser cookies belong to the upstream origin, not the loopback proxy, and there are no `--cookie` or `--cookie-file` flags yet. Authenticated/public production sites may show login pages or fail because of Secure/Domain/SameSite cookies, SSO, anti-bot checks, or hard-coded origin assumptions. Do not attempt browser-profile cookie discovery or promise production-site compatibility.

### Shared sessions

A session is shared when the human passes `--share`, or when their config sets `share = true`. It gets a public link so they can review from another device. **Do not add `--share` yourself or change the human's settings** unless they ask: a shared session passes through the `dis.run` relay. Only if they ask to share by default, run `discuss config set share true`, then verify with `discuss config`. Use `--no-share` to keep one run local. `discuss help` lists common tasks.

When `session.started.payload.publicUrl` is present:

- Give the human that exact link. Discuss does not open a browser for a shared session, so the link is how they reach the review.
- Keep using `url`, `apiBaseUrl`, and `endpoints` for every API call. They stay on loopback. Never send API calls to `publicUrl`.
- Edits you make with `POST /api/source` apply at once. A shared session does not hold them for the human's OK, and `POST /api/proposals` is not needed.
- The human cannot edit blocks, request rewrites, or record voice notes from the shared page. Expect ordinary threads and replies only.

Only Markdown, diff, and image reviews can be shared. `--share` with an HTML prototype, a live URL, `pr`, or `demo` exits 2. If sharing comes from config, those reviews run locally with a warning on stderr; tell the human the review is on this machine only. If the relay cannot be reached, discuss exits 1 before `session.started`; report the error, and offer `--no-share` for a local review.

### Verdict options

When the user wants an explicit final review decision (for example, "review this plan, then tell me approved or declined"), pass `--verdict-options` before any `diff` subcommand. Keep it to 2-4 short labels; decline/blocker-style options should usually require feedback with `!` so the transcript explains why.

DSL grammar: `id[:label][:style][!]` separated by `|`.

- `id` is required and must match `[a-z0-9_-]+`; it becomes `optionId`.
- `label` defaults to the title-cased id.
- `style` is `positive`, `neutral`, or `negative`; default is `neutral`.
- trailing `!` makes feedback required for that option.
- specs need at least 2 options; duplicate ids and case-insensitive duplicate labels are rejected with exit code 2.

```
discuss --verdict-options 'approved:Approve|declined:Decline:negative!' plan.md
```

Use `--verdict-prompt "..."` only when the default finish-review prompt needs project-specific wording; without `--verdict-options` it warns on stderr and does nothing. Shell-quote the options because the DSL uses `|` between choices and `!` for required feedback, and both are shell metacharacters.

When `session.done` arrives, read `payload.verdict` if present: `optionId` is the stable choice id, `label` is the displayed button text, `feedback` is the human explanation when supplied, and `decidedAt` is the decision timestamp.

## Preflight: Ensure `discuss` is installed

Run `command -v discuss` (via Bash). If it resolves to a path, skip ahead to Step 0.

If it doesn't resolve, the binary isn't on PATH. Ask the user:

> `discuss` isn't on your PATH. Install it now? (runs `curl -sSL https://raw.githubusercontent.com/codesoda/discuss-cli/main/install.sh | sh`)

On yes, run the install command via Bash. On completion, retry `command -v discuss`.

If it still doesn't resolve, fall back to the absolute install path: `~/.discuss/bin/discuss`. Check it exists and is executable — if so, use that path for every subsequent call to `discuss` in this session. If it also doesn't exist, report the install failed and stop.

If the user declines the install, stop.

## Step 0: Find the monitor-type tool

**discuss must be launched through a monitor-type tool whenever one exists.** A monitor-type tool is any primitive that (a) runs a long-lived command in the background and (b) delivers each stdout line back to you as a notification. That is exactly the contract discuss is built for: the process stays up for the whole review, and every newline-delimited JSON event it prints wakes you with the user's latest thread or reply. No polling, no log scraping, no blocked turn.

Harnesses name these tools differently. Look for whichever pair exists in the current context:

| Harness | Launch | Stop |
|---|---|---|
| Claude Code | `Monitor` | `TaskStop` |
| pi | `monitor_start` | `monitor_stop` |
| other | any "run in background + stream stdout to me" tool | its stop/kill call |

In Claude Code, `Monitor` and `TaskStop` may be deferred tools. Load their schemas before calling them:

```
ToolSearch(query: "select:Monitor,TaskStop", max_results: 2)
```

**Check that the monitor can stay up.** A review can last hours. Use Option A only when the loaded monitor tool offers a `persistent` option (or no deadline). Some Claude Code versions have a `Monitor` with only `timeout_ms`, capped at 30 minutes. That monitor stops mid-review and takes discuss down with it. With such a monitor, use **Option A2**. Do not work around the cap with `tail -F` and timed re-arms: each re-arm wakes you and re-reads the whole conversation. Never pass the event stream through `grep --line-buffered` either: macOS grep holds back the last line until another arrives, so the reviewer's newest comment never reaches you and the browser shows "Claude is on it…" forever.

## Step 1: Launch discuss and choose an event strategy

Use Option A when the monitor can stay up for the whole review (`persistent` or no deadline). If it has only a bounded deadline, use Option A2 instead; do not launch discuss inside that monitor. Only when no monitor-type tool is available use Option B, the polling fallback. The rest of the steps are the same once you have events flowing.

### Option A — monitor-type tool (preferred)

Run `discuss` directly as the monitor's command. Two things NOT to do:

- Do NOT launch it with a plain blocking Bash call — discuss is a server that runs until the user finishes the review, so the call would hold your turn hostage for the entire session.
- Do NOT launch it via Bash with `run_in_background` — you would then have to poll a log file for events, which is the thing the monitor exists to avoid.

The monitor treats each stdout line from its command as an event notification delivered to chat, which is exactly how discuss's newline-delimited JSON events are meant to be consumed.

**Never pass `--no-open`** — the browser must open by default; the human reviews there. If a session seems to have started silently, check the flags before assuming a server problem.

**The command string must start with `discuss`** — commands beginning with `discuss` are pre-approved and start immediately; any prefix (`cd … && discuss`, `VAR=x discuss`, `git … | discuss`) requires human approval before the monitor can start. Never prefix with `cd`: the monitor already runs in the session's working directory, so launch from the right cwd and pass repo-relative or absolute paths instead. When piping content in, prefer the heredoc form (`discuss - <<'EOF' … EOF`, which starts with `discuss`) over an upstream-command pipe.

**File, live-URL, or PR mode** (Claude Code):

```
Monitor(
  description: "discuss events for <file>",
  command: "discuss \"$ARGUMENTS\"",
  persistent: true
)
```

The same launch in pi — same command string, same `persistent`, plus an `instruction` that rides along with every wake-up:

```
monitor_start(
  description: "discuss events for <file>",
  command: "discuss \"$ARGUMENTS\"",
  persistent: true,
  instruction: "Each line is a discuss event. Post a take on thread.created and a follow-up take on reply.added, per the discuss skill."
)
```

**Stdin mode** — pipe the markdown content into `discuss -`. Use a heredoc to keep the content readable in the monitor command:

```
Monitor(
  description: "discuss events for staged-diff review",
  command: "discuss - <<'DISCUSS_EOF'\n# Staged Diff Review\n\n## src/foo.rs\n\n... markdown body ...\nDISCUSS_EOF",
  persistent: true
)
```

Avoid piping another command's output in (`git diff … | discuss -`) — the command no longer starts with `discuss` and needs human approval. For diffs use `discuss diff` (starts with `discuss`, pre-approved); otherwise capture the content first and use the heredoc form.

Notes:

- `persistent: true` is required — discuss is a long-running server that only exits when the user is done. Without it the monitor will time out mid-review and take discuss down with it.
- Do NOT redirect stderr. Monitor-type tools keep stderr out of the event stream (Claude Code writes it to the task output file, pi to a temp log), so discuss's `review UI/API: …` stderr line can't pollute the JSON events — but `2>&1` would fold it in.
- Record the id returned by the launch call (`task_id` from Monitor, monitor id from `monitor_start`) — you need it to stop the session later.
- Launch without `--port`. Discuss asks the OS for a free port, so concurrent sessions do not collide; each session's actual address arrives in its own `session.started` payload. Explicit `--port 7777` remains available only when a predictable exact bind is required, and fails rather than falling back if occupied.
- If the file does not exist (or an explicit port is occupied), discuss exits immediately without emitting `session.started`. Read the monitor's stderr log to surface the error, then stop.
- In stdin mode, you typically already have the markdown in hand (you generated it). Keep a copy in your scratchpad if you need it later for anchor snippets — there's no file to re-read.

### Option A2 — background job + event waiter (monitor without `persistent`)

Use this when the monitor-type tool has a deadline and no `persistent` option. Two background jobs replace it. The waiter wakes on actionable events and on lifecycle, PR, and source events; ignore lifecycle events without narration.

**1. Start discuss as a background job** (Claude Code: `Bash` with `run_in_background: true`). The command still starts with `discuss`. Write events to a file in your scratchpad (keep this directory for the waiter and this session only):

```bash
SESSION_DIR=$(mktemp -d /tmp/discuss-session.XXXXXX)
discuss "$ARGUMENTS" > "$SESSION_DIR/events.jsonl" 2> "$SESSION_DIR/stderr.log"
```

Then read `session.started` from the first line of `events.jsonl` (retry for a few seconds). Retain its `endpoints` as in Step 2. If no line appears, read `stderr.log`, report the error, and stop.

**2. Wait for the next event with a second background job.** This skill's directory contains `wait-event.sh`. It checks the file every 2 seconds and exits on any complete non-`prompt.suggest_done` line, including lifecycle, PR import/summary, and source events. Handle actionable events; ignore nonterminal lifecycle events without narration. Keep `session.done` as a necessary terminal wake so you can stop the session.

```bash
bash <skill-dir>/wait-event.sh "$SESSION_DIR/events.jsonl" 1 "$STATE_URL"
```

- The first line of stdout is `LINES=<n>` unless the state endpoint stops answering and the waiter prints only `{"event": "session.done"}`. Handle the event lines after `LINES=<n>` as in Step 3, then start the waiter again with `<n>` as the second argument.
- `{"event": "session.done"}`, or a `session.done` event line, means the session ended. Summarize and stop.
- To stop early, stop both background jobs.

### Option B — Polling fallback (only when no monitor-type tool is available)

Use this only when no monitor-type background tool is enabled in the current context. If one is available under any name, use Option A when it supports `persistent` or has no deadline; use Option A2 when it has only a bounded deadline.

**1. Start discuss in the background:**

```bash
SESSION_DIR=$(mktemp -d /tmp/discuss-session.XXXXXX)
EVENT_LOG="$SESSION_DIR/events.jsonl"
ERROR_LOG="$SESSION_DIR/startup.err"
discuss "$ARGUMENTS" >"$EVENT_LOG" 2>"$ERROR_LOG" &
DISCUSS_PID=$!
STARTED_PAYLOAD=
for _ in $(seq 1 20); do
  STARTED_PAYLOAD=$(jq -cer 'select(.kind == "session.started") | .payload' "$EVENT_LOG" 2>/dev/null | head -n 1)
  [ -n "$STARTED_PAYLOAD" ] && break
  sleep 0.25
done
[ -n "$STARTED_PAYLOAD" ] || { cat "$ERROR_LOG"; exit 1; }
printf '%s\n' "$STARTED_PAYLOAD" >"$SESSION_DIR/session-started.json"

API_BASE=$(printf '%s' "$STARTED_PAYLOAD" | jq -r '.apiBaseUrl')
STATE_URL=$(printf '%s' "$STARTED_PAYLOAD" | jq -r '.endpoints.state')
EVENTS_URL=$(printf '%s' "$STARTED_PAYLOAD" | jq -r '.endpoints.events')
CREATE_THREAD_URL=$(printf '%s' "$STARTED_PAYLOAD" | jq -r '.endpoints.createThread')
TAKE_TEMPLATE=$(printf '%s' "$STARTED_PAYLOAD" | jq -r '.endpoints.addTakeTemplate')
ACTIVITY_TEMPLATE=$(printf '%s' "$STARTED_PAYLOAD" | jq -r '.endpoints.threadActivityTemplate')
RESOLVE_TEMPLATE=$(printf '%s' "$STARTED_PAYLOAD" | jq -r '.endpoints.resolveTemplate')
UNRESOLVE_TEMPLATE=$(printf '%s' "$STARTED_PAYLOAD" | jq -r '.endpoints.unresolveTemplate')
DONE_URL=$(printf '%s' "$STARTED_PAYLOAD" | jq -r '.endpoints.done')
curl -s "$STATE_URL" | jq -e 'has("threads")' > /dev/null \
  || { cat "$ERROR_LOG"; exit 1; }
```

Launch without `--port` and do not probe a port range. In live mode both actual listener addresses come from `session.started`; never assume the proxy is adjacent to the API unless the human explicitly supplied `--port`. `$SESSION_DIR` is unique per process; retain it, `$DISCUSS_PID`, and the saved `session-started.json` as that session's identity and endpoint state. Never reuse one session's variables or logs for another concurrent session. Use `$API_BASE` only for API routes not represented in the endpoint map, and never use `$proxyUrl` for Discuss REST mutations.

**2. Enter the event loop — blocking poller:**

This skill's directory (the directory containing this SKILL.md) also contains `poller.sh`. Call it via Bash (blocking, timeout 600000ms). Its first argument is the exact reported state URL; it polls that endpoint every 5 seconds and exits as soon as something changes:

```bash
bash <skill-dir>/poller.sh "$STATE_URL"
```

On the first invocation, pass no baseline — the poller snapshots current state itself. On every subsequent invocation, pass the baseline captured from the previous run's `snapshot` line (see below).

- Exit 0 → one or more new events; parse stdout (one JSON object per line), handle each, then **immediately re-invoke the poller** with the new baseline.
- Exit 1 → error (API unreachable); report to user and stop.
- Exit 2 → session ended (discuss exited); summarize threads and stop.
- Bash tool timeout → not an error; the session is just quiet. Re-invoke the poller with the same baseline.

**3. Handling events from the poller:**

On exit 0, stdout contains one line per changed thread, followed by a final `snapshot` line:

```json
{"event": "thread.created", "thread": { ...full thread object... }}
{"event": "thread.updated", "thread": { ...full thread object... }, "prev_count": 1, "current_count": 2}
{"event": "snapshot", "baseline": {"<thread-id>": 2, "<thread-id>": 0}}
```

Handle every `thread.created` and `thread.updated` line exactly as you would `thread.created` and `reply.added` monitor events (see Step 3). On exit 2 the last line is `{"event": "session.done"}` — treat it as the signal to stop and summarize.

**Baseline handling:** always pass the `baseline` object from the `snapshot` line to the next poller invocation — do NOT re-fetch state to rebuild it yourself, or events that arrive in between will be silently dropped. If you post a reply or take while handling an event, bump that thread's count in the baseline first so your own post doesn't re-fire:

```bash
BASELINE=$(echo "$BASELINE" | jq -c --arg id "$THREAD_ID" '.[$id] += 1')
```

Optionally `Read` the markdown source afterward for context on anchor snippets (file mode only).

## Step 2: Confirm startup and retain the endpoint map

The first notification from the monitor should be a `session.started` event:

```json
{"kind":"session.started","at":"...","payload":{"url":"http://127.0.0.1:<os-assigned-port>","apiBaseUrl":"http://127.0.0.1:<os-assigned-port>","endpoints":{"state":".../api/state","events":".../api/events","createThread":".../api/threads","addTakeTemplate":".../api/threads/{threadId}/takes","threadActivityTemplate":".../api/threads/{threadId}/activity","resolveTemplate":".../api/threads/{threadId}/resolve","unresolveTemplate":".../api/threads/{threadId}/unresolve","blocksTemplate":".../api/files/{fileId}/blocks","done":".../api/done"},"agentInstructions":["..."],"source_file":"...","started_at":"..."}}
```

Treat `payload.url`, `payload.apiBaseUrl`, and the complete `payload.endpoints` object as authoritative session state. Keep the exact payload associated with its monitor id when running multiple sessions. Use `endpoints.state`, `endpoints.events`, `endpoints.createThread`, and `endpoints.done` directly; replace the literal `{threadId}` in `endpoints.addTakeTemplate` for takes, `endpoints.threadActivityTemplate` for activity, and `endpoints.resolveTemplate` / `endpoints.unresolveTemplate` for resolution changes; replace the literal `{fileId}` in `endpoints.blocksTemplate` when fetching block anchors. Use `apiBaseUrl` only for routes absent from the endpoint map. `proxyUrl` is present only for `mode: "live"`; it is the iframe website origin and must never be used for Discuss REST mutations. Live payloads also include the unchanged `upstreamUrl`.

If the monitor ends without emitting `session.started`, startup failed before readiness and no partial session exists. Read its stderr log for the error, report it, and stop.

Do not narrate the session in main-agent chat; the review UI shows takes and activity. Ordinary work tool calls are fine; keep blockers and the final handoff brief.

## Step 3: Event loop

Notifications arrive on the monitor's own schedule — you don't poll. Each notification line is one JSON event. Takes and drafts are broadcast via SSE only (not stdout), so your own `/takes` writes never echo back — no self-echo tracking needed.

Actionable events: `thread.created`, `reply.added`. Lifecycle events (`session.started`, `session.done`, `thread.resolved`, `thread.deleted`, `thread.unresolved`, `prompt.suggest_done`) need no chat narration.

`prompt.suggest_done` means the idle timeout elapsed with no review page open; it is suppressed while any page event stream is open and fires once per quiet stretch. Keep waiting without a chat update. Do not end the session for it.

### `thread.created` (new thread opened by the user)

Before reading or working on a new open thread, substitute `{threadId}` into the retained `endpoints.threadActivityTemplate` and POST `{"status":"thinking"}`. Renew before the 120-second lease expires while working. POST `{"status":"replying"}` immediately before a take; if you do not post a take, POST `{"status":"idle"}` only while the thread remains open. If any activity request returns 409 `thread_resolved`, re-fetch state and decide whether a response warrants reopening before retrying activity; never send idle while still resolved. Activity is ephemeral, SSE-only and never part of the transcript. Do not use `proxyUrl`.

```bash
ACTIVITY_URL=${ACTIVITY_TEMPLATE/'{threadId}'/"$THREAD_ID"}
curl -s -X POST "$ACTIVITY_URL" -H 'Content-Type: application/json' -d '{"status":"thinking"}'
# Repeat with "replying" before posting a take, or "idle" when leaving without one.
```

1. Read `anchorStart`, `anchorEnd`, `snippet`, `text`, and optional `imageAnchor` / `elementAnchor` from the payload.
2. For markdown/diff threads, locate the anchored region using `snippet`. For image threads, resolve `fileId` through the `files` field fetched from `endpoints.state` and inspect `imageAnchor`'s percentage coordinates. For static HTML threads, use `breadcrumb`, `elementAnchor.selector`, and `elementAnchor.outerHtml`. For live threads, also use `elementAnchor.route` and `elementAnchor.accessibleName`; selectors are route-scoped and must not be interpreted against a different SPA route.
3. Read the user's comment in `text`.
   - **Voice notes:** when the payload has `audioPath`, the user held on the block and talked; `text` contains the configured local command's transcript, or a "🎤 Voice note (Ns)" placeholder if transcription failed. Use the existing transcript; only transcribe the file locally when the placeholder remains (with an installed local tool such as mlx-whisper or whisper.cpp; never upload the audio). Start the take with `Heard: "…"` so the user can catch a bad transcription, then answer it like a typed comment. Read for intent and ignore ums and false starts. If no local transcriber is available, say so in the take.
4. Form a take specific to the anchored content: answer, critique, or add the missing piece. For a settled answer, use one or two sentences; expand only for a substantive question or disagreement. Do not duplicate the take in main-agent chat.
5. Post it as a **take**, not a reply. Replace `{threadId}` in the retained `endpoints.addTakeTemplate` value:

```bash
TAKE_URL=${TAKE_TEMPLATE/'{threadId}'/"$THREAD_ID"}
curl -s -X POST "$TAKE_URL" \
  -H 'Content-Type: application/json' \
  -d '{"text":"..."}'
```

### `reply.added` (the user replied in a thread)

Replies come only from the human (the API uses `/replies` for humans, `/takes` for you). Any `reply.added` event is a new user message.

1. Fetch full state first from the retained map: `curl -s "$STATE_URL"` — parse the thread, its resolution, and all replies/takes in order.
2. Read the latest reply in context. Decide: is this a question, a challenge, or a genuine opening for more commentary? If it's closure ("thanks", "got it", "makes sense"), stay silent; do not send activity for a resolved thread.
3. If a response is warranted and the thread is resolved, reopen it via the substituted `endpoints.unresolveTemplate` **before** posting `{"status":"thinking"}` to `endpoints.threadActivityTemplate`. Otherwise post thinking on the open thread before working; renew before 120 seconds if work continues.
4. If responding, POST `{"status":"replying"}` before another take to the same thread; otherwise POST `{"status":"idle"}` only if the thread remains open. On 409 `thread_resolved` from any activity request, re-fetch context and decide whether to reopen; skip idle while still resolved.

After answering, resolve only if the question is settled **and any required work is complete**, using `{"decision":"...","resolvedBy":"agent"}` on the substituted `endpoints.resolveTemplate`. Never resolve promised but unfinished work. The reviewer can reopen an agent-resolved thread. Attribution is caller-declared, not authenticated: the server accepts either `resolvedBy` value from any caller; omitted `resolvedBy` on legacy requests means unspecified, not user-resolved. Do not resolve on mere acknowledgment or when further clarification is needed.

### `thread.resolved` / `thread.deleted`

No agent action or chat acknowledgment is needed.

## Pre-annotating an edited document

When **you** edited the document under review (you rewrote the plan, then launched discuss for approval), you can pre-annotate it with leading takes before the human comments — guided review markers the reviewer sees the moment the browser opens. `session.started.payload.agentInstructions` and `endpoints.blocksTemplate` advertise the capability; treat `payload.endpoints` as authoritative and never construct routes by hand.

1. **Compute anchors.** Fetch `endpoints.state` to get the `files` array, substitute the target `{fileId}` into `endpoints.blocksTemplate`, and GET it. The response is `{fileId, sourceVersion, blocks: [{index, snippet, breadcrumb}]}` — the server's own segmentation into 1-based commentable blocks, the same units as `anchorStart`. Match each of your edits to a block `index` and note the returned `sourceVersion`.
2. **Create annotations.** For each meaningful change, POST to `endpoints.createThread` with `kind: "agent"`, the anchor range, the block `snippet`, the `sourceVersion`, and prose covering: what changed, why, and what the reviewer should verify. The server allocates an `a-N` thread and stores your text as its opening take (`takeId` in the response); on `409 stale_source_version`, re-fetch blocks and retry.
3. **Annotate intent, not mechanics.** One annotation per logical change; stay silent on mechanical changes (same rule as diff mode).
4. **Event handling.** Ignore `thread.created` echoes whose `id` starts with `a-` — those are your own annotations (unlike takes, `thread.created` does echo to stdout). Respond normally when `reply.added` arrives on them. The human resolving an agent thread means "reviewed this change"; if you push new markdown via `POST /api/source`, your `a-N` threads need `threadAnchors` entries like any other active thread.

## Step 4: Stop conditions

End the session and shut down when any of these happen:

- The user types "stop", "end session", "kill it", or similar in chat.
- The monitored task exits on its own (user quit the browser, server crashed, `session.done` event arrived). No further notifications will arrive.
- The user starts a new unrelated task — don't linger.

On stop:

1. Stop the monitored task so discuss shuts down with it — `TaskStop(task_id: <id>)` in Claude Code, `monitor_stop(id: <id>)` in pi.
2. Summarize: each thread, a one-line takeaway, resolution state.

## API reference

Use the exact `session.started.payload.endpoints` value wherever a mapped key exists: `$STATE_URL`, `$EVENTS_URL`, `$CREATE_THREAD_URL`, substituted `$TAKE_TEMPLATE`, substituted `$ACTIVITY_TEMPLATE`, `$RESOLVE_TEMPLATE`, `$UNRESOLVE_TEMPLATE`, and `$DONE_URL`. Construct only routes absent from that map against `$API_BASE`. Request/response is JSON.

| Method | Path | Body | Purpose |
|---|---|---|---|
| GET | `/api/state` | — | Full snapshot: threads, replies, takes, drafts, verdictConfig, `fileSourceVersions` |
| GET | `/api/events` | — | SSE stream (alternative to stdout) |
| GET | `/api/files/{fileId}/raw` | — | Startup-stable bytes for an image file |
| GET | `/api/files/{fileId}/download` | — | The file's current content as an attachment named after the file (used by the page's Download file button) |
| GET | `/files/{fileId}` | — | Served HTML prototype document |
| POST | `/api/anchors/resolve` | `{fileId?, detachedThreadIds, sourceVersion?}` | Browser reports detached HTML anchors; stale file version returns `409 stale_source_version` |
| GET | `/api/files/{fileId}/blocks` | — | Server's commentable-block segmentation `{fileId, sourceVersion, blocks: [{index, snippet, breadcrumb}]}` for computing anchors (markdown/diff only) |
| POST | `/api/threads` | Text: `{fileId?, anchorStart, anchorEnd, snippet, text}`; image adds `{imageAnchor}`; HTML adds `{breadcrumb, elementAnchor}` and uses zero numeric anchors; optional `kind: "agent"` stores `text` as the opening take and returns `takeId` | Create a thread. User threads are rare via API; `kind: "agent"` is how you pre-annotate. `fileId` required with multiple files. |
| POST | `/api/audio` | raw audio body (`audio/webm`, `audio/ogg`, `audio/mp4`, `audio/mpeg`, `audio/wav`) | Browser voice-note upload; returns `{audioId, audioPath, transcript}` (`transcript` is a string or null). The request waits for transcription, up to 120 seconds. Pass `audioId` to `POST /api/threads` (markdown/diff only) |
| GET | `/api/audio/{audioId}` | — | Play back a saved voice note |
| DELETE | `/api/threads/{id}` | — | Soft delete (`kind = "user"` or `"agent"`; prepopulated returns 403) |
| POST | `/api/threads/{id}/replies` | `{text}` | **Human** reply. Do NOT use as the agent. |
| POST | `/api/threads/{id}/takes` | `{text}` | **Agent** take. This is your primary tool. |
| POST | `/api/threads/{id}/activity` | `{status: "thinking" \| "replying" \| "idle"}` | Use substituted `endpoints.threadActivityTemplate`; active lease expires in 120 seconds; renew while working, idle if no take. SSE-only. |
| POST | `/api/threads/{id}/resolve` | `{decision?, resolvedBy: "agent"}` | Use substituted `endpoints.resolveTemplate` after answering and completing required work; browser uses `resolvedBy: "user"`. |
| POST | `/api/threads/{id}/unresolve` | — | Use substituted `endpoints.unresolveTemplate` to reopen. |
| POST | `/api/source` | Markdown: `{markdown, fileId?, threadAnchors, summary?}`; static HTML: `{html, fileId?, threadAnchors?}` | Update a file in the running session (see below). HTML `threadAnchors` must be omitted or `[]`; 16 MiB body limit. Hold edits applies to Markdown only |
| POST | `/api/files` | `{path}` | Add a contained HTML file from disk; returns `201 {file: {id, path, kind}}` and emits `file.added` on SSE and stdout |
| GET | `/api/proposals` | — | `{holdAgentEdits, sourceVersion, proposals}`: the proposal waiting on each file, if any |
| POST | `/api/proposals` | `{markdown, summary, baseVersion, fileId?}` | Propose a full rewrite. Nothing changes until the user accepts (see below) |
| GET | `/api/blocks/{idx}` | — (`?fileId=` with multiple files) | One block's markdown source, line range and `sourceVersion` (used by the browser's edit mode) |
| PATCH | `/api/blocks/{idx}` | `{markdown, sourceVersion, fileId?}` | Replace one block; the server re-anchors that file's threads itself (see below) |
| POST | `/api/done` | `{verdict: {optionId, feedback?}}` when verdict options are configured; otherwise optional/ignored | Finish the review. With verdict options, missing body is `400 bad_request`; unknown `optionId` or missing required feedback is `400 validation_error`. |

### Live source updates (`POST /api/source`)

If you regenerate the markdown mid-session (e.g. the user fixed code under review and you rebuilt the diff summary), push the new source into the running session instead of restarting it. You own the re-anchor decision: send the full new markdown plus one entry per **active** thread **on that file** — either its new anchor position or `"orphaned": true` if its content no longer exists. Coverage is strict and scoped per file; the request is rejected (and nothing changes) if any of that file's active threads is missing, or if you reference a thread from another file. In multi-file sessions pass `fileId`; single-file sessions default to the only file.

```json
{
  "markdown": "...entire new document...",
  "threadAnchors": [
    { "threadId": "u-1", "anchorStart": 4, "anchorEnd": 4, "snippet": "optional refreshed snippet" },
    { "threadId": "u-2", "orphaned": true }
  ]
}
```

Anchors are 1-based indices of commentable block elements (headings, paragraphs, list items, code blocks, tables) in document order — the same units as `anchorStart` on `thread.created`. On success the server re-renders, bumps `sourceVersion` (visible in `/api/state`), and broadcasts `source.updated` on SSE and stdout; the browser swaps the document in place and keeps every conversation. Orphaned threads stay visible to the user, flagged as orphaned. You may pass `sourceVersion` when creating threads via `POST /api/threads` to get a `409 stale_source_version` instead of anchoring against a document that changed under you. For HTML, compare the version of that file in `/api/state.fileSourceVersions`; updates to other files do not make its anchors stale. HTML pushes emit `source.updated` with `kind: "html"` and no `markdown`; they do not re-anchor threads with `threadAnchors`. `POST /api/anchors/resolve` also accepts this file version and rejects stale reports with 409.

### Live block editing (the user edits too)

The browser has an edit mode: the user clicks a block, edits its markdown, and the server splices it into that file's source, re-anchors the file's threads itself, bumps `sourceVersion`, and broadcasts the same `source.updated` event. Only markdown files are editable; diff, image and HTML panes stay read-only. Consequences for you:

- **`sourceVersion` moves without you.** Always read anchors and snippets from the latest `source.updated` payload (or re-fetch `/api/state`) before computing a `POST /api/source` push, and expect `409 stale_source_version` races on `POST /api/threads` — retry against the fresh state.
- **The file on disk follows the session.** Each applied edit is written back to the edited file atomically (debounced ~500 ms). If a file changes *outside* discuss, writes to it stop rather than clobber it and `source.save_failed {reason: "external_change"}` is emitted — from then on the in-session document (from `source.updated` and the PATCH responses) is the truth, not the file. Your own `POST /api/source` pushes count as in-session, so a user edit after your push still persists. With `--no-save` or stdin input, edits stay in memory and the user sees a "not saved to file" hint.
- You normally have no reason to call `PATCH /api/blocks/{idx}` yourself — `POST /api/source` with explicit re-anchors is your protocol; the block endpoint exists so the browser doesn't have to re-anchor.

### Rewrites wait for the user's OK (proposals)

When the user asks you to rewrite a document, or a large part of it, **propose** it. Never `POST /api/source` a rewrite and never write the file yourself.

1. Read the current markdown and `sourceVersion` from the latest `source.updated` payload or `/api/state`.
2. `POST /api/proposals` with `{markdown: "...entire new document...", summary: "one short line for the ribbon", baseVersion: <that sourceVersion>, fileId?}`. You don't send thread anchors: the server diffs old and new block by block and re-anchors threads itself when the user accepts.
3. The browser shows a ribbon above the doc. The user can accept all, review and pick blocks, or discard. The doc and the file stay as they were until then. Keep handling threads while you wait.

Rules:

- **One proposal per file.** A new one replaces the waiting one.
- `409 stale_source_version` means the doc changed while you wrote. Re-read and propose again. `422 no_changes` means your markdown matches the doc.
- **The hold switch** ("Hold edits" in the header) is on by default for file sessions. While it is on, your ordinary `POST /api/source` pushes on Markdown files come back `202 {held: true, proposal}` and also wait in the ribbon. Add `summary` to those pushes so the ribbon says what changed. Held responses include `threadAnchorPolicy: "mechanical_on_accept"`: supplied `threadAnchors` are not applied because they describe the full rewrite, while the reviewer may accept only some hunks. Acceptance carries anchors mechanically and preserves row selections. An unchanged-markdown push with anchor updates returns `422 held_anchor_update`; disable Hold edits and resend if explicit anchor/snippet/orphan changes are intended.

### Show the user you're working (`POST /api/agent/status`)

Threads show "Waiting for agent…" before activity is reported; the required per-thread activity lease replaces that generic indicator while you work. Before a longer job (a search, a data query, a rewrite), also set a status so the header shows a spinner pill:

```bash
curl -s -X POST "$API_BASE/api/agent/status" -H 'Content-Type: application/json' \
  -d '{"id":"quotes","label":"Finding customer quotes","threadId":"u-3"}'
```

- `label` is a few plain words. `id` defaults to `"main"`; give jobs their own ids to show several at once.
- `threadId` ties the status to a thread: the thread shows your label, and your next take on it clears the status.
- Clear it with `{"id":"quotes","done":true}` when the job doesn't end in a take. Statuses expire after 10 minutes anyway.
- `GET /api/agent/status` lists the current ones. Statuses go to the browser only, never to stdout.

## Stdout event kinds

- `session.started` → `{url, apiBaseUrl, publicUrl?, proxyUrl?, upstreamUrl?, endpoints, agentInstructions, mode, source_file, files_count, started_at, git_args?}` — `endpoints` contains `state`, `events`, `createThread`, `addTakeTemplate`, `threadActivityTemplate`, `resolveTemplate`, and `unresolveTemplate` (all with literal `{threadId}`), `blocksTemplate` (with literal `{fileId}`), and `done`; `mode: "live"` includes `proxyUrl` and `upstreamUrl`, while ordinary sessions omit both; a shared session adds `publicUrl`, the link to give the human
- `session.done` → final transcript payload with optional `verdict: {optionId, label, feedback?, decidedAt}`
Voice audio paths are session-local: `session.done` and saved transcript archives omit `audioId` and `audioPath`. Process shutdown removes the audio; consume it during the session.

- `thread.created` → `{id, fileId, kind, anchorStart, anchorEnd, imageAnchor?, elementAnchor?, audioId?, audioPath?, snippet, text, breadcrumb, createdAt}`; image breadcrumbs identify pin coordinates (`pin N at X%,Y%`) or region bounds (`region N from X%,Y% to X%,Y%`), static HTML anchors include selector fallbacks and `outerHtml`, and live anchors additionally include `route` and `accessibleName`. `kind: "agent"` with an `a-N` id is the echo of your own pre-annotation — ignore it
- `thread.resolved` → `{threadId, resolution: {decision, resolvedAt, resolvedBy?}}`
- `thread.unresolved` → `{threadId}`
- `thread.deleted` → `{threadId}`
- `reply.added` → `{id, threadId, text, createdAt}` — human reply
- `source.updated` → `{fileId, kind?, renderedHtml, threadAnchors, orphanedThreadIds, sourceVersion, markdown?}` — a source update was applied; HTML uses `kind: "html"` and omits `markdown` (echo of your own `POST /api/source`, another agent's, or a user block edit in the browser)
- `file.added` → `{file: {id, path, kind}}` — an HTML file was added to the running session; use its id for subsequent threads and source updates
- `source.save_failed` → `{reason, message, path}` — a user edit could not be written back to its source file (`reason`: `"external_change"` or `"io_error"`); the in-session document remains the truth
- `rewrite.requested` → `{fileId, instruction, sourceVersion}` — the user pressed **Rewrite** in the browser. `instruction` may be empty; then rewrite for clarity and brevity. Answer with `POST /api/proposals`, never `/api/source`
- `proposal.accepted` → `{proposalId, fileId, acceptedHunkIds, rejectedHunks: [{id, oldMarkdown, newMarkdown}], sourceVersion}` — the accepted blocks are now in the doc and on disk (a `source.updated` arrives too). The user turned down `rejectedHunks`: don't push those changes again unless asked
- `proposal.discarded` → `{proposalId, fileId, reason: "user", redoRequested, summary}` — the user threw the proposal away. With `redoRequested: true` the doc moved on under it: re-read the latest doc and propose again with the same intent
- `prompt.suggest_done` → `{idle_for_secs}`; lifecycle, informational. Fires once when no review page is open for `idle_timeout_secs`

**Not on stdout:** `take.added`, `draft.updated`, `draft.cleared`, `proposal.created`, `proposal.hold_changed` — these are SSE-only (browser UI), so they never surface here.

## Authoring markdown for syntax highlighting

When you generate the markdown to review (especially in stdin mode), tag every code fence with a language so the browser can highlight it. Untagged fences render as plain text.

**Common languages:** `rust`, `typescript`, `tsx`, `jsx`, `javascript`, `python`, `go`, `java`, `c`, `cpp`, `csharp`, `ruby`, `php`, `swift`, `kotlin`, `bash`, `shell`, `json`, `toml`, `yaml`, `markdown`, `html`, `css`, `scss`, `sql`, `hcl`, `dockerfile`, `nginx`, `ini`, `xml`, `regex`, `graphql`.

**Diffs:** use `diff` for plain diffs, or `diff-<language>` (e.g. `diff-rust`, `diff-typescript`) for language-aware highlighting on top of the +/- gutter.

**Anything else:** Prism supports ~300 languages. If you need one not listed above, check [prismjs.com/#supported-languages](https://prismjs.com/#supported-languages) — discuss loads grammars on demand. The list above is curated; the website is authoritative and may include languages added after this skill was written.

## Tone for takes

- Be specific to the anchored content, not generic.
- Push back when you disagree; don't flatter.
- Cite the source doc when relevant ("line 24 says X, but...").
- Settled takes should be one or two sentences; expand only for substantive questions or disagreements. Do not repeat them in main-agent chat.
- If you don't know, say so. Don't speculate.
