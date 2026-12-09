# Discuss review UI

Open `/?ui=next` to preview the new UI in any review mode, including pull request reviews and all three offline demo scenarios. The default URL still uses `discuss.html`. The Rust server renders and stamps the document, seeds review state and preferences, and serves the built UI. The preview uses the same REST API and review WebSocket as the default page.

## Build and test

Use the Node version in `.node-version` and npm 11.19.1. Run from the repository root:

```sh
npm --prefix web ci
npm --prefix web run build
npm --prefix web run check:siteplane
npm --prefix web run check:drift
cargo build
```

Commit `assets/ui/index.html` with the source changes. `build` type-checks the UI and emits one HTML file with inlined CSS and JavaScript. The artifact check validates the server injection markers and their order, and checks the embedded notices. The drift check compares two builds to the checked-in artifact. Cargo and installed binaries use this artifact directly and do not require Node, a web dev server, or registry access.

Run `node --test web/tests/session-sync.test.mjs web/tests/review-drafts.test.mjs web/tests/review-model.test.mjs` for the frontend state tests. Set `PLAYWRIGHT_MODULE` to your Playwright package's `index.mjs`, then run `node --test web/tests/{markdown-anchors,review-diff,review-image,review-voice}.test.mjs tests/browser/{review-ui-assets,review-pr-demo-preview}.mjs` for the browser checks. The demo check verifies the exact PR publication preview and local simulation without publishing to GitHub. Set `CHROME_BIN` only if not using the matching Playwright Chromium install.

Run `DISCUSS_SHARED_BROWSER=1 cargo test --test relay shared_browser -- --nocapture` with the same browser environment to check two shared viewers through the loopback fixture. It does not contact a deployed relay.

## Dependencies

Siteplane 2.1.0 source is checked in under `src/siteplane/`. It follows `nuc-pr-review`'s versioned-registry approach, with no dashboard application code. `siteplane-lock.json` records item provenance and source hashes. The base stylesheet loads once. `node web/scripts/install-siteplane.mjs` is an explicit networked maintenance command. It does not run during `npm ci`, builds, or at runtime. Review changes to the source, lock, and notices together.

The build includes the npm Prism grammar inventory so the browser can load its grammars on demand without a network fetch. Mermaid remains a separate asset served by Discuss. Keep the server's initial state and rendered-file seeds before the bundled module and preferences before the theme bootstrap.
