# Discuss review UI

Open the URL printed by `discuss` to start a review. The same bundled UI serves every review mode, including pull request reviews and all three offline demo scenarios. Rust renders and stamps the document, seeds review state and preferences, and serves the bundle at `/`.

## Build and test

Use the Node version in `.node-version` and npm 11.19.1. Run from the repository root:

```sh
npm --prefix web ci
npm --prefix web run build
npm --prefix web run check:siteplane
npm --prefix web run check:drift
cargo build
```

Commit `assets/ui/index.html` and `assets/mermaid.min.js` when a build changes them. The build type-checks the UI, emits one HTML file with inlined CSS and JavaScript, and packages the official Mermaid browser build with its notices. The artifact check validates the HTML injection markers, their order, and its embedded notices. The drift check compares two builds to both checked-in assets. Cargo and installed binaries use those assets directly and do not require Node, a web dev server, or registry access.

Run `node --test web/tests/{session-sync,review-drafts,review-model,review-pr-state,review-pr-publication,review-activity,review-thread-selection}.test.mjs` for the frontend state tests. Set `PLAYWRIGHT_MODULE` to your Playwright package's `index.mjs`, then run `node --test web/tests/{markdown-anchors,review-diff,review-image,review-voice}.test.mjs tests/browser/{review-ui-assets,review-pr-demo-preview,review-editing-recovery,sse-recovery}.mjs` for the browser checks. The demo check verifies the exact PR publication preview and local simulation without publishing to GitHub. Set `CHROME_BIN` only if not using the matching Playwright Chromium install.

Run `DISCUSS_SHARED_BROWSER=1 cargo test --test relay shared_browser -- --nocapture` with the same browser environment to check two shared viewers through the loopback fixture. It does not contact a deployed relay.

## Dependencies

Siteplane 2.1.0 source is checked in under `src/siteplane/`. It follows `nuc-pr-review`'s versioned-registry approach, with no dashboard application code. `siteplane-lock.json` records item provenance and source hashes. The base stylesheet loads once. `node web/scripts/install-siteplane.mjs` is an explicit networked maintenance command. It does not run during `npm ci`, builds, or at runtime. Review changes to the source, lock, and notices together.

The build includes the npm Prism grammar inventory so the browser can load its grammars on demand without a network fetch. Mermaid is pinned in npm and remains a separate asset served by Discuss only when a diagram appears. The full renderer stays below 6 MiB, and it is not part of the seeded HTML. Keep the server's initial state and rendered-file seeds before the bundled module and preferences before the theme bootstrap.
