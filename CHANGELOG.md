# Changelog

All notable changes to `discuss` are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

## [0.15.0] - 2026-12-16

### Added

- `discuss help` groups common tasks, including ways to share and manage settings.
- **Download file** in the review toolbar saves the file you are reading, with its current content and its own name. It follows the file you switch to, and it works in a shared review. A diff pane downloads as `<name>.diff`, and piped input as `stdin.md`.
- `discuss config` shows effective settings and sources. `set` and `unset` edit user or project settings while keeping other keys and comments.

### Changed

- **Breaking:** `discuss pr` now honors `share = true` and `DISCUSS_SHARE=true`, even for private repositories. Use `--no-share` to keep a review local. Anyone with the link can download the overview and diffs, read discussions and drafts, participate, mark files viewed, and finish. The relay uses HTTPS without end-to-end encryption.
- **Breaking:** PR reviews no longer post to GitHub. Removed the review editor, generated summary, confirmation, publication callbacks, and related API routes and events. Ordinary drafts and agent takes remain. After import, **Done** ends the review and emits the transcript, even with unresolved threads. The offline Example PR uses the same discussion-only flow.
- The review page gives the document the full width on phones. Files and threads open in side panels, and the comment box stays above the keyboard. The desktop review keeps its three-pane layout. The CLI bundles the new page; no frontend server or Node.js install is needed.

### Fixed

- Config load errors no longer print a `transcription_command` value.
- Updated the bundled Mermaid renderer to 12.4.1 to address advisories affecting the previous version. The renderer loads from Discuss only when a review displays a Mermaid diagram.
- **HTML threads show a short label** — the sidebar now shows just the clicked element and its text, like `div.step (4) “2 · After skip 3”`, on one line. The CSS selector and full page path no longer crowd the thread header. Agents still get both in the thread payload.

## [0.14.0] - 2026-12-07

### Added

- **Review from another device** — `discuss --share plan.md` gives the session a public link such as `https://x7km2p9qr4tn.dis.run`, so you can review from a phone or another computer while `discuss` runs on a machine with no screen. `discuss` dials out to the relay at `dis.run`; it opens no inbound port. Anyone with the link can read, comment, reply, resolve, and finish the review. The session passes through `dis.run` over HTTPS and is not end-to-end encrypted. Set `share = true` in `~/.discuss/discuss.config.toml` (or `DISCUSS_SHARE=true`) to share every review from one machine, `--no-share` to keep one run local, and `relay_url` (or `DISCUSS_RELAY_URL`) to use another relay. `session.started` adds `publicUrl`; every other URL stays on loopback. Markdown, diff, and image reviews can be shared. Block editing, rewrite requests, voice notes, and held agent edits are off in a shared session, and its theme and layout changes are not saved.

### Changed

- **The review page waits longer between reconnect attempts** — when the event socket keeps failing, the wait doubles from 1 second up to 30 seconds. The page marks the review finished when the server closes the socket with code 4410.

- **The review page gets live updates over a WebSocket** — the page opens `GET /api/ws` in place of the `/api/events?client=page` SSE stream and the 30-second heartbeat requests. The socket carries the same events and `stream.sync` signals, and an open socket marks the page as open for the idle prompt. Other websites cannot open it. `/api/events` is unchanged for agents.

### Removed

- **`POST /api/heartbeat`** — this browser-internal route is gone; the page no longer calls it.
- **`?client=page` on `/api/events`** — the page-only SSE variant is gone; the query is now ignored.

## [0.13.0] - 2026-12-01

### Added

- **Comment on a region of an image** — drag on an image to select a rectangle, or focus the image and press **R** to select one with the arrow keys and **Enter**. Region threads carry `imageAnchor: {xPct, yPct, xEndPct, yEndPct}` in basis points, and their breadcrumb reads `region N from X%,Y% to X%,Y%`. Point pins and existing `{xPct, yPct}` anchors work as before.

- **Update HTML prototypes without restarting** — save a changed prototype, then push it into the open session with `POST /api/source`; its iframe reloads and element threads detach or reattach as needed. `POST /api/files` adds another HTML file from the original prototype's directory or a subfolder for side-by-side review. Per-file source versions reject stale anchor reports and thread creation. Closes [#61](https://github.com/codesoda/discuss-cli/issues/61).

### Changed

- **Review controls sit next to the document** — a gear beside Discuss opens Settings for appearance, **Collapsible sections** (replaces the old "Fold sections" switch in the theme menu) and **Review changes before applying**. The content pane's mode menu shows **Comment / Edit** for Markdown and **Comment / Interact** for prototypes and live apps, with **Request rewrite…** under the Markdown modes. A pencil beside each Markdown block edits that one block. **Expand all / Collapse all threads** moved to the top of the resolved-count dropdown, and `discuss demo` picks its scenario from a separate Demo mode bar.

- **Clearer agent status** — the header shows agent status in place of draft and open counts while the agent works. Unanswered comments read "Waiting for agent"; "Agent thinking" and "Agent replying" show only when the agent reports them.

### Fixed

- **Wide markdown images cut off** — images in a markdown doc now shrink to fit the doc column and keep their aspect ratio, as image review and Mermaid diagrams already do. Smaller images keep their natural size. Closes [#70](https://github.com/codesoda/discuss-cli/issues/70).

- **Missed agent replies after SSE gaps** — the review page now recovers takes, replies, resolutions, deletes and drafts that were saved while its event stream was disconnected, lagging, or not yet subscribed during page load. It does this without a reload, without losing unsent text or pending changes, and without going back to older state. Closes [#73](https://github.com/codesoda/discuss-cli/issues/73).

## [0.12.0] - 2026-11-26

### Added

- **`install.sh --from-source`** — explicitly builds a release binary from the local checkout and installs it plus the `/discuss` skill links; fails clearly when not run from a checkout. `install.sh --help` documents the options and unknown options are rejected.

- **Agent reply activity and attributed resolution** — agents announce per-thread thinking/replying through an ephemeral SSE-only lease, write concise takes without duplicating them in chat, and may resolve answered threads after completing required work with agent attribution. Agents explicitly reopen resolved threads via `/unresolve` before responding to clarifications; PR discussion remains private until explicit reviewer confirmation.

- **Live block editing** — the document is writable from the review itself. An **Edit** toggle in the header (or the `E` key) switches the document pane from click-to-comment to click-to-edit: clicking any commentable block (headings, paragraphs, list items, code blocks, blockquotes, front matter, a whole table or a single row) swaps it for a textarea holding that block's raw markdown, styled to the block's own typography. ⌘Enter or blur saves, Esc cancels. The server maps anchor indices to source lines from the same render plan that stamps them, splices the replacement into exactly that line range (every byte outside the block is untouched), re-renders, re-anchors every thread on the file itself (blocks before the edit keep their anchors, blocks after shift by the anchor-count delta, rows inside an edited table keep theirs, threads on a deleted block orphan), bumps `sourceVersion`, and broadcasts the existing `source.updated` event, so other tabs and observing agents follow along. New endpoints: `GET /api/blocks/{idx}` and `PATCH /api/blocks/{idx}` (`409 stale_source_version` on a version mismatch, applied atomically or not at all); both take `fileId` in multi-file sessions, and diff, image and HTML panes are read-only (`422 uneditable_file`), where the toggle hides and clicks keep commenting. `GET /api/files/{id}/blocks` now reports Markdown blocks' `lineStart`/`lineEnd`; synthetic diff positions are omitted. An open editor survives `source.updated` re-renders and file switches with its draft intact; if its source changed or moved, saving is blocked so the draft cannot overwrite an unrelated block. A stale save re-fetches and retries at most once when the block is untouched. Each applied edit is written back to its file, debounced ~500 ms and atomic (temp file + rename); detected external changes stop writes and emit `source.save_failed {reason: "external_change"}` (also a browser toast). Saves preserve file permissions, serialize concurrent writers, recheck source content immediately before replacement, and flush on graceful shutdown. External-change detection is best-effort: portable check-and-rename cannot exclude an uncooperative writer in the final read/rename interval. Stdin and `--no-save` sessions edit in memory: block responses carry `persisted: false` and the editor shows a "not saved to file" hint. Edit mode is remembered between sessions through the `editMode` preference in `~/.discuss/prefs.json`.

### Changed

- **Commenting is the default HTML prototype mode** — selecting an element no longer drops the review back into pass-through mode, so consecutive comments need no re-arming. The header toggle is now **Interact** (still `I`): press it when you want clicks to drive the prototype — walk a flow, flip a toggle — and press it again to return to commenting. A banner shows while Interact mode is on; commenting mode is unmarked because it is the default.

- **Compact table presentation** — tighter spacing, header styling, alignment-preserving defaults, horizontal scrolling and an overflow fade. Existing server-stamped whole-table and row anchors are preserved, with gutter markers repositioned on resize.

- **Held-back rewrites** — Claude can propose a whole new version of a document that waits for your OK. `POST /api/proposals` (`{markdown, summary, baseVersion, fileId?}`) stores the new version without touching the doc or the file; the server lines old and new up block by block and turns the differences into hunks. A ribbon above the doc reads "Claude proposed a rewrite · N blocks changed" with **Review**, **Accept all** and **Discard**. Review strikes through each changed block in place and shows the new text in a card under it with **✓ Use** / **✗ Skip**; **Apply N of M** splices in just the chosen hunks, re-anchors threads (comments on untouched blocks follow them, comments on removed blocks orphan), bumps `sourceVersion`, and saves the file through the existing debounced atomic write. One proposal per file; a new one replaces the old. If the doc changes first, the ribbon says the proposal is out of date and offers **Ask Claude to redo**. A **Rewrite** button sends an optional instruction to the agent as `rewrite.requested`, and a **Hold edits** switch (on by default for file sessions) turns the agent's ordinary `POST /api/source` pushes on Markdown files into proposals (`202 {held: true, proposal}`). New stdout events: `rewrite.requested`, `proposal.accepted` (with the rejected hunks, so the agent doesn't push them again) and `proposal.discarded` (with `redoRequested`). Closes [#66](https://github.com/codesoda/discuss-cli/issues/66).

- **You can see when Claude is working** — a thread whose latest comment is yours shows a small "Claude is on it…" spinner until the agent's take lands, fading to "No reply yet" after five minutes, and the header shows a pill with how many comments are waiting. For longer jobs the agent can set its own labels with `POST /api/agent/status {id?, label, threadId?, done?}`; several can show at once, a take on the tied thread clears its status, and stale ones expire after ten minutes. `GET /api/agent/status` lists them and the browser follows `agent.status` over SSE (never stdout).
- **A lighter, more readable page** — the document sits in a centred 680 px column with roomier margins, larger type and calmer headings; the comment panel is white with a hairline divider instead of a grey bar; tables keep the comment marker without forcing a horizontal scroll bar; and comment badges are small speech bubbles in theme colours.
- **Tables size their columns sensibly** — short columns stay on one line and words never split mid-word, so long quotes don't squeeze a narrow column.
- **Turn off folding sections** — the theme menu has a "Fold sections" switch, remembered across sessions. Editing a heading no longer folds its section shut.
- **A tidier top bar** — one primary action, quiet tool buttons, a one-line brand, and a narrower comment pane that remembers the width you drag it to.
- **Finish review closes the tab** — after a successful finish the review tab closes itself. If the browser refuses (it only allows this for tabs the CLI opened), the done banner stays up as before.
- **Hold-to-talk voice notes** — opt in with a `transcription_command` (see [configuration](config.md)); in markdown and diff files, press and hold still on a block for a quarter second (or hover it and hold `V`), talk, and let go. The clip is uploaded to `POST /api/audio`, saved to a per-process temp folder, and attached to a new thread that plays back in its panel. `thread.created` carries `audioId` and `audioPath` so the agent can transcribe the clip locally; Discuss runs the configured engine-independent command and uses its stdout as the transcript, falling back to audio-only on failure. Moving the pointer before the hold fires keeps normal click and select behaviour, and Esc cancels a recording. Closes [#65](https://github.com/codesoda/discuss-cli/issues/65).

### Fixed

- **Readable document links** — theme-aware link colours also apply to visited links.

- **UI settings are remembered between sessions** — ⌘ Enter to send, the theme, and the file-sidebar collapse state survive closing a review. Each session binds a fresh port, so the browser treated every run as a new origin and started with empty `localStorage`; these preferences now live in `~/.discuss/prefs.json`, seeded into the page at render and written back through `POST /api/prefs`. Settings saved by an earlier build in the browser are not carried over, so each one needs to be set once more.
- **A quiet review no longer wakes the agent every 10 minutes** — `prompt.suggest_done` now fires only when no review page is open, and once per quiet stretch instead of every `idle_timeout_secs`. The page's `/api/events?client=page` stream marks it open, so a background tab whose heartbeat timers the browser throttles no longer looks closed. Each ping woke a monitoring agent and cost it a full context read.
- **Skill: a launch route for monitors without `persistent`** — some Claude Code `Monitor` versions stop after at most 30 minutes. The skill now runs discuss as a background job with the new `wait-event.sh` waiter (Option A2) instead of timed `tail -F` re-arms.

## [0.11.1] - 2026-09-14

### Added

- **Resizable, compact file sidebar** — drag the sidebar's right edge to adjust its width, use keyboard controls for accessible resizing, or double-click to reset. Collapsing and reopening preserves the chosen width for the session. Tighter row padding, smaller icons, and reduced spacing give filenames more room.

- **Expanded self-contained demo** — one `discuss demo` launch now exposes the existing six-file feature tour, a deterministic synthetic private-first PR review, and a bundled running local-app review through a shared header switcher. The PR scenario uses the production import/state/UI contracts for nested changed files, GitHub-style diffs, imported issue/review/inline discussion, local takes, Viewed progression, editable Finish Review, and exact GFM confirmation; its exclusive demo execution mode generates a local summary and simulates OK locally, making `gh`, agent publication events, and the real publisher unreachable. The mini app serves root-relative CSS/JavaScript, an app API, and SPA routes in-process on its own loopback origin, then uses the production live proxy and inspector for route-scoped element anchors, markers, and canned responses. All five listeners bind before readiness, demo update checks stay offline, history stays disabled, and no LLM, GitHub authentication, external app process, or public network is required. README video/GIF and the deterministic recording pipeline now cover both workflows. Closes [#56](https://github.com/codesoda/discuss-cli/issues/56).

## [0.11.0] - 2026-09-04

### Added

- **Private-first GitHub PR review** — `discuss pr <full-github-pr-url>` starts a loopback-only PR session and automatically loads it by invoking the user's authenticated `gh` CLI plus read-only `git` commands; Discuss never receives or stores the token. Missing `gh` fails before readiness with macOS, Windows, Linux, and authentication instructions. Metadata and discussion fetches run concurrently with a temporary filtered clone, immutable base/head SHAs are verified, and exactly one aggregate git diff becomes a GFM overview plus one anchored diff file per changed path with existing discussion provenance. PR diffs use ten unchanged context lines by default, configurable with `discuss pr --unified <N>`. Every new thread and answer remains local by default. Finish Review supports PR actions, editable summary/comments, explicit include controls, an exact GFM confirmation step, grouped inline review publication, resolvable thread replies, and retry-safe direct publication through authenticated `gh`; nothing reaches GitHub before the reviewer confirms OK. Changed files appear in a GitHub-style expandable folder tree, and diff headers/hunks/additions/deletions use self-contained GitHub-like colors even when Prism's diff grammar is unavailable. Each diff header carries its addition/deletion totals and has a dedicated whole-file comment button instead of acting as a generic click target, plus a **Viewed** control that records the file, timestamp, and immutable PR head SHA, marks the sidebar entry with an eye indicator, animates the closing header into that entry, and advances to the next unviewed file. Standalone PR comments and separate OAuth/token configuration remain out of scope. Closes [#51](https://github.com/codesoda/discuss-cli/issues/51).

- **Live website review** — a sole HTTP/S URL starts a fixed-upstream reverse proxy on a second loopback origin and loads that origin in the review iframe. Root-relative assets, application `/api/*` routes, request bodies, and WebSockets stay with the upstream; HTML responses receive frame-header/CSP neutralization, an early service-worker guard, and the element inspector, while non-HTML bytes stream unchanged. Same-upstream redirects remain proxied and cross-origin redirects require explicit reviewer confirmation. SPA `pushState`, `replaceState`, `popstate`, and hash changes are reported to the parent, with route and accessible-name context persisted on element anchors. Startup reports `mode: "live"`, `upstreamUrl`, `proxyUrl`, and the existing API endpoint map after both listeners bind; Done/external shutdown terminates both. Authentication remains explicit out-of-scope for v1 because upstream cookies do not implicitly belong to the loopback proxy origin. Closes [#32](https://github.com/codesoda/discuss-cli/issues/32).

## [0.10.0] - 2026-08-30

### Added

- **Row-level table comments** — markdown tables retain their whole-table anchor for compatibility and now add a server-stamped anchor for each header/body row, so clicking a cell or selecting text targets that specific row. Row threads use row-limited snippets and identifying breadcrumbs, while their markers stay aligned in the table wrapper gutter instead of entering the table layout. A dependency-free Chrome DevTools Protocol smoke test covers row selection, persistence, and marker placement. Closes [#45](https://github.com/codesoda/discuss-cli/issues/45).

- **What’s new version history** — when the header detects an available update, its version badge now opens a popover containing the GitHub release notes for every stable version newer than the running binary, plus the existing copyable `discuss update -y` command. Release-history lookup is non-fatal and uses the same process-lifetime cache as the latest-version check.

### Changed

- **Server-stamped markdown anchors** — commentable block indices are now planned and stamped into rendered HTML by the same server-side AST pass that serves `GET /api/files/{fileId}/blocks`. The browser consumes those stamps instead of independently re-segmenting the DOM, eliminating drift between browser and agent anchors and providing the single source of truth used by row-level table anchors. Closes [#43](https://github.com/codesoda/discuss-cli/issues/43).

## [0.9.1] - 2026-08-28

### Added

- **Demo mode** — `discuss demo` opens a fully bundled six-file feature gallery: the feature-tour GIF (selected on load), two revised markdown documents pre-annotated with agent takes anchored to the changed passages, a matching diff, a dashboard screenshot, and a self-contained HTML prototype. Every file is embedded in the binary (which grows by roughly the size of the tour GIF, ~3 MB), and the session takes no file arguments of its own. A deterministic Demo agent answers threads you open and replies you send, in-process after a ~1.5 s pause, as ordinary takes over the normal SSE flow — tailored follow-ups on the pre-seeded threads, kind-aware prose (markdown, diff, image pin, HTML element) on your own — and stays silent once a thread is resolved, deleted, or the review is finished. No agent session, no LLM, no history writes; the review page still loads Prism syntax highlighting from a CDN and runs the usual release check, so with no network the demo runs minus code highlighting and per-line diff comments. Top-level flags go first: `discuss --port 4000 --no-open demo`.
- **Collapsible file sidebar** — multi-file sessions can collapse the sidebar from full width to a ~50px icon rail with per-kind file icons (markdown, diff, image, HTML) and compact open-thread badges. The toggle is a labelled button whose tooltip and `aria-expanded` state track the sidebar, and each file button keeps its path as a hover tooltip plus an accessible name mirroring the visible row — path, the kind tag when one is shown, and the open-thread count — so the rail stays legible to screen readers once the names and badges shrink away. Defaults to expanded and persists to `localStorage` under `discuss-files-collapsed` — a UI preference only, and, like the theme preference, scoped to the session's origin, so it carries across sessions only when you pin a fixed `--port`.

## [0.9.0] - 2026-08-27

### Added

- **Agent-initiated review annotations** — agents that edited the document under review can now pre-annotate it before the human comments. `POST /api/threads` accepts an optional `kind: "agent"` that allocates an `a-N` thread whose opening prose is stored as its first take, rendered in the browser with the pending-take visual language and the normal reply/resolve/delete lifecycle. A new `GET /api/files/{fileId}/blocks` endpoint returns the server's commentable-block segmentation (index, snippet, breadcrumb, `sourceVersion`) so agents can compute anchors without reimplementing the markdown splitter, and `session.started` advertises the capability via a new `agentInstructions` line and an `endpoints.blocksTemplate` entry. Closes [#39](https://github.com/codesoda/discuss-cli/issues/39).

- **Prominent thread navigation** — the "X of Y resolved" control moved out of the muted header meta text into the right-hand tool area next to "Show all", restyled as a real bordered button with a ▾ caret and an accent state while its thread-summary popover is open; the popover now anchors to the right edge of the header. Open thread panels gain ‹ / › buttons that step to the previous/next thread in the same order the summary popover uses (file order → anchor position → creation order), switching files when needed; ‹ disables on the first thread and › on the last. Closes [#40](https://github.com/codesoda/discuss-cli/issues/40).

### Fixed

- **Tables are now commentable in markdown reviews** — each rendered GFM table gets a `.table-wrap` anchor (the same pattern as code blocks' `.pre-wrap`), so clicking a table or selecting cell text opens the comment affordance instead of doing nothing. The server-side block splitter counts each table as one block to match, so `GET /api/files/{fileId}/blocks` and agent-computed anchors stay in lockstep with the browser. Closes [#36](https://github.com/codesoda/discuss-cli/issues/36).

## [0.8.0] - 2026-08-25

### Added

- **Header version badge with update check** — the browser header now reads "Discuss" and shows the running version. `GET /api/version` performs a non-fatal, cached background check against the latest GitHub release; when a newer version exists the badge becomes a one-click button that copies `discuss update -y` for pasting into a terminal or agent.

- **Concurrent sessions and self-describing startup** — no-override sessions now bind `127.0.0.1:0` directly and use the OS-assigned port, while explicit nonzero CLI, environment, and TOML ports bind exactly and fail on collision without fallback. Startup acquires all required loopback listeners before readiness and releases partial acquisitions on failure. `session.started` preserves its existing fields and adds `apiBaseUrl`, an exact endpoint map, and agent instructions; ordinary sessions omit the optional `proxyUrl`. Stderr now reports `review UI/API: <actual-url>`, and bundled integrations consume reported endpoints instead of scanning ports or assuming `7777`. Closes [#33](https://github.com/codesoda/discuss-cli/issues/33).

## [0.7.0] - 2026-08-24

### Added

- **Thread summary navigation** — the resolved-thread count in the header now opens a popover listing every thread in document order with its status and a short preview. Selecting an entry switches files when needed and opens the matching thread; click-outside and Escape dismiss the popover.
- **Cross-platform releases and installers** — releases now publish native artifacts for Apple Silicon and Intel macOS, x86_64 Linux, and x86_64 Windows, with CI running on both Ubuntu and Windows. A checksum-verifying PowerShell installer installs `discuss.exe`, the self-updater supports Windows zip artifacts, and Windows-safe history filenames plus portable home-directory handling keep runtime behavior consistent across platforms.
- **HTML prototype review with element anchors** — `.html`/`.htm` inputs render in a sandboxed same-origin iframe with an Inspect toggle, hover outline, numbered markers, selector fallback/fuzzy reattachment, and the existing thread/reply/take lifecycle. Relative prototype assets are served through traversal-guarded per-file routes; served HTML receives a local `<base>` and inspector script while CSP meta tags are neutralized. HTML `thread.created` events and transcripts include `elementAnchor { selector, fallbacks, tag, textDigest?, outerHtml }`; `/api/anchors/resolve` persists detached status without emitting agent-facing stdout noise. Mixed-file switching keeps loaded prototype iframes alive. Root-absolute assets, closed shadow-root internals, and live file watching remain out of scope.
- **Image review with pin anchors** — PNG, JPEG, GIF, WebP, and SVG paths can be reviewed alone or alongside markdown/diff files. Images are read once as bytes at startup, rendered through an `<img>` backed by `GET /api/files/{fileId}/raw`, and annotated with numbered percentage-positioned pins. Image threads carry `imageAnchor: {xPct, yPct}` basis-point coordinates while retaining their pin number in `anchorStart`/`anchorEnd`; events and transcripts include the coordinates and a `pin N at X%,Y%` breadcrumb. The browser supports optimistic pin creation, reload-stable saved pins, file switching, focusing from the pin layer, and the existing reply/take/resolve/delete lifecycle. Live `/api/source` updates and server-persisted drafts for unsent pin comments remain out of scope.

### Changed

- HTML prototype reviews now start in Inspect mode, preserve an open comment editor while anchors synchronize, and retain the in-frame highlight for the currently open thread.
- The bundled `/discuss` skill now requires a monitor-type background tool when available, documents both Claude Code and pi launch/stop primitives, keeps launch commands approval-friendly by starting directly with `discuss`, and explicitly leaves browser auto-open enabled.

### Fixed

- Review-shell responses now prevent stale HTML prototype UI from being reused by browser caches.

### Removed

- Removed the redundant one-line `CLAUDE.md` include; agents read `AGENTS.md` directly as the single source of repository instructions.

## [0.6.1] - 2026-08-03

### Changed

- `src/server.rs` (2050 lines) split into a `src/server/` module tree — `mod.rs` (routing, `serve`/`serve_with_ready`, idle timer, shutdown middleware, `resolve_file_id`, bind helpers), `app_state.rs` (`AppState`, `ActivityTracker`, `ShutdownSignal`), `threads.rs`, `drafts.rs`, `source.rs`, `done.rs`, `pages.rs`, and `response.rs` (shared error/asset response helpers). Internal items moved to `pub(super)` visibility; the public surface (`AppState`, `serve`, `serve_with_ready`) and all HTTP behavior are unchanged.

### Fixed

- The mermaid hydration shim no longer assigns mermaid's rendered markup via `innerHTML`. `assets/mermaid-shim.js` now parses the SVG in an inert document with `DOMParser` (`image/svg+xml`, falling back to `text/html`), strips `<script>` elements and `on*` / `javascript:` attributes, imports only the resulting `<svg>` element, and inserts it with `replaceChildren`. Markup that fails to parse surfaces through the existing inline `.mermaid-error` note instead of being injected. Rendering behavior for valid diagrams is unchanged.

- **Text on accent-filled controls in dark mode** — `Save`, the primary buttons in both comment editors, `#finish-review`, `header .toggle.on` and `#selection-popup:hover` fill with `--accent` and set `color: white`. That is 5.1:1 in light mode, but the dark palette lightens `--accent` from `#0b5fff` to `#5a9bff` so it reads against a dark page, which drops white text on it to **2.8:1**. Text on an accent fill now uses a new `--accent-ink` token (`#ffffff` light, `#0a1a33` dark) and measures 6.3:1. `#finish-review.ok` restates `color: white` because its success state swaps to a fixed `#2e7d32` green that is dark in both themes (5.1:1). Light mode is unchanged. The `tests/theme.rs` allowlist rationale was corrected at the same time: "sits on a saturated fill" is not grounds for hardcoding white — only a fill that is itself identical in both palettes is.

- **Dark mode contrast** — the dark theme re-defined the `:root` palette under `html[data-theme="dark"]`, but roughly 25 rules in `discuss.html` bypassed the tokens with literal light-mode colours, so they kept rendering dark-on-dark once the theme flipped. Worst offenders were `#doc-content h3` / `h4` (`#333` / `#444`, measuring 1.4:1 and 1.8:1 against `--bg`) and `#doc-content blockquote` (`#333` at 1.3:1) — body text that was effectively invisible. Also fixed: the resolve/resolved greens (`#2e7d32` on `--decision`, 2.6:1), `.verdict-validation` red on `--card` (2.7:1), the open-thread anchor highlight (`rgba(255,236,139,0.55)` washed out to a pale olive that `--ink` could not sit on, 2.7:1), and a set of light islands in an otherwise dark UI — `.followup` and `.new-thread-editor` textareas and buttons (`background: white`), the `.new-thread-editor` panel (`#fff4f7`), `.mutation-error`, `#doc-content .mermaid-error`, and the `.done-banner`. The fix adds the missing semantic tokens to both palettes (`--ink-soft`, `--ink-softer`, `--field`, `--field-hover`, `--ok-ink`, `--ok-bg-hover`, `--danger`, `--danger-ink`, `--danger-bg`, `--danger-bg-hover`, `--danger-border`, `--teal`, `--grip`, `--highlight-active`, `--accent-dashed-strong`) and points those rules at them, rather than stacking per-rule dark overrides — so a rule added later inherits the right colour instead of reintroducing the bug. Every fixed surface now clears WCAG AA (4.5:1); measured in-page, the three from the original report went 1.4→10.5:1, 1.8→9.1:1, and 1.3→9.0:1. Light mode is unchanged: each new token's light value is the literal it replaced, verified by resolving the light palette and diffing against the previous stylesheet. The `.done-banner` keeps a scoped `html[data-theme="dark"]` override instead of four global tokens, since its greens are used by that one component.

## [0.6.0] - 2026-07-09

### Added

- **Finish-review verdict options** — `--verdict-options <SPEC>` and `--verdict-prompt <TEXT>` let sessions collect an overall review decision at Done time. The DSL is `id[:label][:style][!]` separated by shell-quoted `|` (for example `approved:Approve|declined:Decline:negative!`), with 2+ unique ids/labels, `positive` / `neutral` / `negative` cosmetic styles, and `!` marking feedback-required choices; invalid specs fail fast at startup with exit 2. The browser button is now `#finish-review` (renamed from `#copy-all`): without verdict options behavior is unchanged, while configured sessions open a modal with prompt, always-visible feedback, direct buttons for up to 3 options, or a dropdown plus submit for 4+ options. `/api/state` exposes `verdictConfig`; `/api/done` requires a verdict body only when configured and rejects missing bodies with 400 `bad_request` or unknown options / missing required feedback with 400 `validation_error`, where every rejected verdict is a total no-op (no `session.done`, no history write, no shutdown). Accepted `session.done` payloads and archives gain optional `verdict { optionId, label, feedback?, decidedAt }`.

## [0.5.0] - 2026-07-07

### Added

- **Multi-file review sessions** — `discuss a.md b.md c.md` opens one session over several files. A left sidebar (hidden for single files) lists each file with a kind tag and an open-thread badge; clicking swaps the pre-rendered document in place using the same re-anchor machinery as live source updates. The schema is files-aware: `Source { files }` with per-file ids (`f-1`, `f-2`, … in CLI order), `Thread.file_id` (legacy payloads default to `f-1`), file-scoped new-thread draft keys (`<fileId>|<start>-<end>`, legacy `<start>-<end>` still deserializes), and a `files` array in `/api/state` and the transcript. `fileId` is required on `POST /api/threads`, drafts, and `POST /api/source` when several files are loaded (400 `missing_file_id` / 404 `unknown_file` otherwise); `/api/source` coverage validation is scoped to the updated file and `source.updated` carries `fileId`. Duplicate CLI paths fail loudly with exit 2; `-` (stdin) may appear once anywhere in the list; `.diff`/`.patch` files load as diff-kind sections. Done transcripts group threads by file in CLI order and multi-file history archives land under `multi-<N>-files/`. Closes multi-file portion of [#7](https://github.com/codesoda/discuss-cli/issues/7)'s plan.
- **`discuss diff` — first-class git diff review** — reviews a unified git diff directly, no markdown-wrapper prompt needed. Default is the staged diff (`git diff --cached`); `--unstaged` reviews the working tree; trailing args (`HEAD~3..HEAD`, `main...feature`, paths) are forwarded to `git diff`. Combines with the inline file list: `discuss plan.md notes.md diff HEAD~1..HEAD` reviews the documents and the diff in one session. Each changed file becomes its own sidebar entry rendered through the normal markdown pipeline as a heading (path, `+N −M`, new/deleted/rename/binary notes) plus one fenced `diff-<lang>` block per hunk — Prism's diff-highlight plus the autoloaded grammar give language-aware highlighting, and line-anchored threads land directly on diff lines. `session.started` gains `mode` (`markdown` / `diff` / `mixed`), `files_count`, and `git_args`. Diff output is capped at 5 MB with `DiffError` guidance; override via `--max-diff-bytes <N>` (CLI) > `DISCUSS_MAX_DIFF_BYTES` (env) > `max_diff_bytes` (config); `0` disables. Empty diffs exit with `diff error: no changes to review`. Closes [#7](https://github.com/codesoda/discuss-cli/issues/7).

- Live source updates via `POST /api/source` — an agent that regenerated the markdown mid-session pushes the entire new source plus a re-anchor decision for every active thread (new `anchorStart`/`anchorEnd`/`snippet`/`lineRange`, or `orphaned: true`) in one atomic call. Coverage is strict in both directions: a request missing an active thread, or naming an unknown/deleted one, is rejected with 400 and nothing changes. On success the server swaps the source under the state lock, bumps a `sourceVersion` counter (exposed in `/api/state` and the initial page state), and broadcasts `source.updated { markdown, renderedHtml, threadAnchors, orphanedThreadIds, sourceVersion }` over SSE and stdout. The browser swaps `#doc-content` in place, re-runs anchor indexing / Prism / mermaid / heading minimap, updates thread anchors, and drops any in-flight new-thread selection — conversations survive the edit. Orphaned threads keep their conversation, render with a dashed marker-less "orphaned" badge, and stack below anchored threads. `POST /api/threads` accepts an optional `sourceVersion` for optimistic concurrency: a stale version returns `409 stale_source_version` instead of anchoring a comment onto content that changed underneath it (the browser sends it automatically). Closes [#3](https://github.com/codesoda/discuss-cli/issues/3).

- YAML frontmatter (the leading `---` ... `---` block at the top of a markdown file) renders as a `<details class="front-matter">` containing a `<pre><code class="language-yaml">` of the raw fields, collapsed by default, with a "Front Matter" summary. Body markdown renders unchanged below. The block is intentionally threadable — the existing pre-wrap pass in `discuss.html` treats it like any other code block, so reviewers can comment on a wrong title or missing tag; collapsing hides inner markers via normal `<details>` semantics, re-expanding restores them. Detection and HTML emission live in `src/render.rs` (six new unit tests); CSS in `discuss.html` reuses the existing `--line`, `--bg`, `--muted` custom properties so light and dark themes follow automatically. Closes [#14](https://github.com/codesoda/discuss-cli/issues/14).
- H1 and H2 heading sections are collapsible — each heading wraps its content in a `<details open>` element with nested H2-inside-H1 structure. An inline chevron toggle appears on hover, shifting the heading text right; clicking the heading itself still opens the thread editor. When a section is collapsed, thread markers from hidden anchors aggregate onto the summary as a muted dashed-outline marker stack (capped at 5 visible, `+N` overflow badge). Clicking an aggregated marker expands the section and opens the thread. The aggregation pattern generalizes to any `<details>` wrapper including the frontmatter block. Closes [#13](https://github.com/codesoda/discuss-cli/issues/13).
- Polling fallback for agent integrations without a Monitor-type tool: `skills/discuss/poller.sh` blocks on `/api/state`, emits newline-delimited JSON events (`thread.created`, `thread.updated`, `session.done`) plus a `snapshot` baseline line so no concurrent events are dropped between invocations. `skills/discuss/SKILL.md` documents the fallback as Option B, gated on Monitor being unavailable.

### Changed
- The **Finish review** button replaces "Done — send to chat" (completed state shows "Finished ✓"); the transcript hand-off behavior is unchanged.
- Bundled `assets/mermaid.min.js` upgraded from a v8-era build to mermaid v11.14.0 (UMD/iife) so modern flowchart syntax (`subgraph X["label"]`, cylinder shapes, `<br/>` in node labels, unicode arrows) renders correctly. The hydration shim was rewritten to use the v10/v11 promise-based `mermaid.render(id, source)` API with `securityLevel: 'loose'`, surfaces parse failures inline as a `.mermaid-error` note instead of failing silently, and now marks `<pre>` blocks with `mermaid-block`/`no-line-numbers` *before* Prism runs. `highlightCodeBlocks()` skips those blocks (no `line-numbers` class, no `Prism.highlightElement`) so mermaid sources are no longer tokenized by Prism before the SVG render lands. Asset size budget bumped from 700 KB to 4 MB to fit v11.

### Fixed
- Bare `discuss` no longer hangs at an interactive prompt in MSYS2 / mintty / Git Bash on Windows. Stdin terminal detection now uses the [`is-terminal`](https://crates.io/crates/is-terminal) crate, which recognizes MSYS pseudo-tty named pipes (`\\msys-*-pty*`) as terminals, instead of `std::io::IsTerminal` which reports them as pipes and sent bare `discuss` into the stdin auto-detect arm where it blocked waiting for EOF. POSIX terminals (Linux, macOS, Windows conhost) are unchanged. The same detection now also gates the `discuss update` interactive-confirm path. Closes [#5](https://github.com/codesoda/discuss-cli/issues/5).

## [0.4.0] - 2026-04-28

### Added
- Browser-side syntax highlighting for fenced code blocks via [Prism](https://prismjs.com/) loaded from unpkg, including language-aware diffs (e.g. ` ```diff-rust `, ` ```diff-typescript `). The autoloader fetches grammars on demand, so any Prism-supported language works; unknown tags fall back to plain `<pre><code>`. Tag every fence with a language — see `skills/discuss/SKILL.md` for the curated list and Prism's site for the full set.
- Light/dark/system theme toggle in the top bar (inline SVG icons; sun/moon/monitor). Persists to `localStorage` under `discuss-theme`. System mode subscribes to `prefers-color-scheme` and updates live. A pre-paint `<head>` bootstrap script applies the saved mode before first paint, preventing the flash of wrong theme on reload. Dark mode also recolors discuss's own UI via `[data-theme="dark"]` overrides on the existing CSS variables.
- Inline comments on code blocks via an optional `lineRange: { start, end }` field on threads. Selecting text inside a single `<pre>` and creating a thread anchors it to those lines; the gutter shows a thin colored bar (faded green when resolved) on the affected line numbers. Whole-block threads still work via the existing click-without-selection path. Schema added to `src/state/types.rs`, propagated through `POST /api/threads`, `/api/state`, `thread.created` events (stdout + SSE), and the Done/history transcript. Server validates `start >= 1` and `end >= start` — otherwise structured 400 `validation_error`.
- Heading minimap pinned to the left edge of the document — collapsed bars (h1–h4) by default, expand into a feathered translucent panel on hover with click-to-scroll and a tooltip per heading. Bar widths scale proportionally to heading text length so the longest heading anchors to the right edge of the panel. The first heading visible in the viewport (or the most recent one scrolled past) gets an accent-colored highlight, updated on scroll via `requestAnimationFrame`. Hovered bars grow vertically into the surrounding gap (negative margins keep flex layout stable, `border-radius: 999px` caps to a pill shape) without pushing siblings.
- GitHub link in the header bar — sits between the spacer and the "Show all" toggle, opens `https://github.com/codesoda/discuss-cli` in a new tab. Styled to match the existing theme-toggle icon button (32×32, muted color, accent-soft hover tint in both light and dark themes).

### Changed
- `Prism.manual = true` plus a post-hydration `Prism.highlightAllUnder('#doc-content')` call lets the page control highlighting timing rather than auto-running on `DOMContentLoaded`. Prism's `complete` hook re-runs `renderMarkers` so the line-range gutter bars settle once the autoloader finishes any deferred grammar load.
- Removed trailing blank space below short documents: `.workspace-grid` now uses `align-items: start` so panes hug their content instead of stretching to viewport, and a column gradient on the grid (card / divider / bg) preserves the per-column background colors when cells stop short. `reposition()` measures pane-right's vertical padding via `getComputedStyle` and matches `threadsHost.minHeight` to pane-left's content area so neither pane outgrows the other. Pane bottom padding tightened from 180px to 80px.

## [0.3.0] - 2026-04-27

### Added
- Read markdown from stdin: `discuss -` reads stdin explicitly, and bare `discuss` with a piped (non-TTY) stdin auto-detects and reads stdin too. Bare `discuss` in an interactive terminal still prints help (on stderr) and exits with code 2 — preserving the contract from clap's previous `arg_required_else_help`. In stdin mode the `session.started` event reports `source_file: "<stdin>"` and history archives fall back to `.../unnamed/<timestamp>.json`. Lets agents pipe generated markdown (e.g. a summary of `git diff --cached`) straight into a review without writing a temp file. `/discuss` skill updated with stdin Monitor examples.
- `Cargo.toml` declares `rust-version = "1.88"` so the codebase fails with an actionable MSRV error on older toolchains.

### Changed
- `Cargo.toml` upgraded from `edition = "2021"` to `edition = "2024"`. `cargo fix --edition` applied; `unsafe { env::set_var(...) }` blocks added in test-only env helpers (with SAFETY comments referencing the existing `env_mutex()` serialization), and one `if let` chain in `src/launch.rs` switched to `let_chains` syntax. No public-API or runtime-behavior changes.
- Renamed `src/state/mod.rs` to `src/state.rs` so `state` follows the sibling-file module convention used elsewhere in the crate. No code changes; module path is unchanged.

### Fixed
- `/discuss` skill used a `Bash run_in_background` + "call Monitor on the task ID" pattern that does not match Monitor's actual API (Monitor runs its own command; it does not accept a task ID). Claude Code CLI improvised around the mismatch, but Claude Code App did not — events never streamed and the session appeared to hang after the browser launched. Step 1 now launches `discuss` via `Monitor(command, persistent: true)` directly; Step 4 stops via `TaskStop(task_id)`. `TaskStop` added to `allowed-tools`.

### Known limitations
- On Windows running under MSYS2 / mintty / Git Bash, `std::io::IsTerminal::is_terminal()` returns `false` at an interactive prompt (those shells use a named-pipe pseudo-tty rather than the conhost console). Bare `discuss` will fall into the stdin auto-detect arm and block on `read_to_string` instead of printing help. Workaround: use `discuss -` (explicit stdin), `discuss file.md` (file path), or `discuss --help` on those terminals. Tracked in [#5](https://github.com/codesoda/discuss-cli/issues/5); POSIX terminals (Linux, macOS, Windows conhost) work correctly.

## [0.2.0] - 2026-04-24

### Added
- `/discuss` skill at `skills/discuss/SKILL.md` for Claude Code, Codex, and other agents honoring `~/.agents/skills/`. Launches `discuss <file>`, streams stdout events via Monitor, and posts "takes" in response to user-opened threads.
- `install.sh` symlinks `skills/discuss/` into `~/.claude/skills/`, `~/.codex/skills/`, and `~/.agents/skills/` when run from a clone.
- Skill self-bootstraps the binary on first use: detects missing `discuss`, prompts the user, runs `curl | sh` the installer, and falls back to `~/.discuss/bin/discuss` if PATH is stale.
- Skill is also installable via `npx skills add codesoda/discuss-cli` (vercel-labs/skills), with the binary bootstrapping lazily on first invocation.
- `README.md` with install paths, agent-first quick start, and API reference.

### Changed
- **Breaking for stdout consumers:** `take.added`, `draft.updated`, and `draft.cleared` events no longer emit to stdout. These kinds remain on the SSE channel for the browser UI. `EventKind::ALL` shrinks from 11 to 8 variants.
- Repository metadata points at `codesoda/discuss-cli` (was `chrisraethke/discuss-cli`).
- `CLAUDE.md` consolidated to a single-line `@AGENTS.md` include; Rust Patterns content moved into `AGENTS.md` so Claude Code and Codex read the same source of truth.

### Removed
- `tasks/prd-discuss-cli.md` (gitignored; the PRD is no longer tracked).

## [0.1.0] - 2026-04-23

### Added
- Canonical first-release smoke test: push the `v0.1.0` tag to trigger `.github/workflows/release.yml`, publish `discuss-v0.1.0-aarch64-apple-darwin.tar.gz`, and attach `checksums-sha256.txt`.
