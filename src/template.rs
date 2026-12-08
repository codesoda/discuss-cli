use std::borrow::Cow;

use crate::assets;

const TEMPLATE: &str = include_str!("../discuss.html");
const PREVIEW_TEMPLATE: &str = include_str!("../assets/ui/index.html");
const DOC_CONTENT_OPEN: &str = "<section id=\"doc-content\">";
const DOC_CONTENT_CLOSE: &str = "</section>";
const INITIAL_STATE_INSERT_BEFORE: &str = "<script>\n(function() {";
const INITIAL_STATE_SCRIPT_OPEN: &str = "<script id=\"discuss-initial-state\">";
const INITIAL_STATE_SCRIPT_CLOSE: &str = "</script>";
const PREFS_SCRIPT_OPEN: &str = "<script id=\"discuss-prefs\">";
const PREFS_SCRIPT_CLOSE: &str = "</script>";
const THEME_BOOTSTRAP_SCRIPT_OPEN: &str = "<script id=\"discuss-theme-bootstrap\">";
const MERMAID_SHIM_SCRIPT_OPEN: &str = "<script id=\"discuss-mermaid-shim\">";
const MERMAID_SHIM_SCRIPT_CLOSE: &str = "</script>";
const RENDERED_FILES_SCRIPT_OPEN: &str = "<script id=\"discuss-rendered-files\">";
const RENDERED_FILES_SCRIPT_CLOSE: &str = "</script>";

/// `prefs_json` carries the cross-session UI preferences read from disk. When
/// present, it is injected ahead of the pre-paint theme bootstrap, which needs
/// the saved theme before the first paint. `None` injects nothing and the page
/// uses its first-run defaults.
pub fn render_page(
    rendered_markdown: &str,
    initial_state_json: &str,
    rendered_files_json: &str,
    prefs_json: Option<&str>,
) -> String {
    let page = inject_doc_content(TEMPLATE, rendered_markdown);
    let page = match prefs_json {
        Some(prefs_json) => inject_prefs(&page, prefs_json),
        None => page,
    };
    let page = inject_initial_state(&page, initial_state_json);
    let page = inject_rendered_files(&page, rendered_files_json);
    inject_mermaid_shim(&page)
}

/// Fill only markers in the precompiled shell, never text from a rendered file.
pub(crate) fn render_preview_page(
    rendered_markdown: &str,
    initial_state_json: &str,
    rendered_files_json: &str,
    prefs_json: Option<&str>,
) -> String {
    let seeds = [
        (
            PREFS_SCRIPT_OPEN,
            PREFS_SCRIPT_CLOSE,
            prefs_json.map(|json| {
                Cow::Owned(format!(
                    "window.__DISCUSS_PREFS__ = {};",
                    js_safe_json(json)
                ))
            }),
        ),
        (
            INITIAL_STATE_SCRIPT_OPEN,
            INITIAL_STATE_SCRIPT_CLOSE,
            Some(Cow::Owned(format!(
                "window.__DISCUSS_INITIAL_STATE__ = {};",
                js_safe_json(initial_state_json)
            ))),
        ),
        (
            RENDERED_FILES_SCRIPT_OPEN,
            RENDERED_FILES_SCRIPT_CLOSE,
            Some(Cow::Owned(format!(
                "window.__DISCUSS_RENDERED_FILES__ = {};",
                js_safe_json(rendered_files_json)
            ))),
        ),
        (
            MERMAID_SHIM_SCRIPT_OPEN,
            MERMAID_SHIM_SCRIPT_CLOSE,
            Some(Cow::Borrowed(assets::mermaid_shim_js())),
        ),
        (
            DOC_CONTENT_OPEN,
            DOC_CONTENT_CLOSE,
            Some(Cow::Borrowed(rendered_markdown)),
        ),
    ];
    let mut html = String::with_capacity(
        PREVIEW_TEMPLATE.len()
            + seeds
                .iter()
                .map(|(_, _, body)| body.as_ref().map_or(0, |text| text.len()))
                .sum::<usize>(),
    );
    let mut template = PREVIEW_TEMPLATE;
    for (open, close, body) in seeds {
        let (before, after_open) = template
            .split_once(open)
            .expect("precompiled shell must contain the next injection marker");
        template = after_open
            .strip_prefix(close)
            .expect("precompiled shell injection markers must be empty");
        html.push_str(before);
        if let Some(body) = body {
            html.push_str(open);
            html.push('\n');
            html.push_str(&body);
            html.push('\n');
            html.push_str(close);
        }
    }
    html.push_str(template);
    html
}

/// Demo sessions must not initiate public fetches. Removing the external
/// Prism tags leaves the existing local prefix-based diff colors and all
/// non-highlighting review behavior intact; normal sessions retain the tags.
pub(crate) fn without_external_prism_assets(page: String) -> String {
    let mut offline = page
        .lines()
        .filter(|line| !line.contains("https://unpkg.com/prismjs@"))
        .collect::<Vec<_>>()
        .join("\n");
    if page.ends_with('\n') {
        offline.push('\n');
    }
    offline
}

fn inject_doc_content(template: &str, rendered_markdown: &str) -> String {
    let section_start =
        find_doc_content_open(template).expect("bundled template must contain #doc-content");
    let content_start = section_start + DOC_CONTENT_OPEN.len();
    let section_end = template[content_start..]
        .find(DOC_CONTENT_CLOSE)
        .map(|index| content_start + index)
        .expect("bundled template #doc-content must close");

    let mut page = String::with_capacity(
        template.len() - (section_end - content_start) + rendered_markdown.len() + 2,
    );
    page.push_str(&template[..content_start]);
    page.push('\n');
    page.push_str(rendered_markdown);
    if !rendered_markdown.ends_with('\n') {
        page.push('\n');
    }
    page.push_str(&template[section_end..]);
    page
}

fn find_doc_content_open(html: &str) -> Option<usize> {
    let search_start = html
        .find("<body")
        .and_then(|body_start| html[body_start..].find('>').map(|end| body_start + end + 1))
        .unwrap_or(0);

    html[search_start..]
        .find(DOC_CONTENT_OPEN)
        .map(|index| search_start + index)
}

fn inject_prefs(page: &str, prefs_json: &str) -> String {
    let prefs_script = format!(
        "{PREFS_SCRIPT_OPEN}\nwindow.__DISCUSS_PREFS__ = {};\n{PREFS_SCRIPT_CLOSE}\n\n",
        js_safe_json(prefs_json)
    );

    let insert_at = page
        .find(THEME_BOOTSTRAP_SCRIPT_OPEN)
        .expect("bundled template must contain the theme bootstrap script");

    let mut rendered = String::with_capacity(page.len() + prefs_script.len());
    rendered.push_str(&page[..insert_at]);
    rendered.push_str(&prefs_script);
    rendered.push_str(&page[insert_at..]);
    rendered
}

fn inject_initial_state(page: &str, initial_state_json: &str) -> String {
    let initial_state_script = format!(
        "{INITIAL_STATE_SCRIPT_OPEN}\nwindow.__DISCUSS_INITIAL_STATE__ = {};\n{INITIAL_STATE_SCRIPT_CLOSE}\n\n",
        js_safe_json(initial_state_json)
    );

    inject_before_main_script(page, &initial_state_script)
}

fn inject_rendered_files(page: &str, rendered_files_json: &str) -> String {
    let rendered_files_script = format!(
        "{RENDERED_FILES_SCRIPT_OPEN}\nwindow.__DISCUSS_RENDERED_FILES__ = {};\n{RENDERED_FILES_SCRIPT_CLOSE}\n\n",
        js_safe_json(rendered_files_json)
    );

    inject_before_main_script(page, &rendered_files_script)
}

fn inject_mermaid_shim(page: &str) -> String {
    let mermaid_shim_script = format!(
        "{MERMAID_SHIM_SCRIPT_OPEN}\n{}\n{MERMAID_SHIM_SCRIPT_CLOSE}\n\n",
        assets::mermaid_shim_js()
    );

    inject_before_main_script(page, &mermaid_shim_script)
}

fn inject_before_main_script(page: &str, insertion: &str) -> String {
    let insert_at = page
        .find(INITIAL_STATE_INSERT_BEFORE)
        .or_else(|| page.find("</body>"))
        .expect("bundled template must contain a script block or closing body");

    let mut rendered = String::with_capacity(page.len() + insertion.len());
    rendered.push_str(&page[..insert_at]);
    rendered.push_str(insertion);
    rendered.push_str(&page[insert_at..]);
    rendered
}

fn js_safe_json(json: &str) -> String {
    json.replace('<', "\\u003c")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc_content_inner(html: &str) -> &str {
        let content_start =
            find_doc_content_open(html).expect("doc-content start") + DOC_CONTENT_OPEN.len();
        let content_end = html[content_start..]
            .find(DOC_CONTENT_CLOSE)
            .expect("doc-content end")
            + content_start;

        &html[content_start..content_end]
    }

    fn without_injected_script(html: &str, script_open: &str, script_close: &str) -> String {
        let script_start = html.find(script_open).expect("injected script start");
        let script_end = html[script_start..]
            .find(script_close)
            .expect("injected script end")
            + script_start
            + script_close.len();
        let trailing_newlines = html[script_end..]
            .chars()
            .take_while(|character| *character == '\n')
            .map(char::len_utf8)
            .sum::<usize>();

        let mut stripped = String::new();
        stripped.push_str(&html[..script_start]);
        stripped.push_str(&html[script_end + trailing_newlines..]);
        stripped
    }

    fn without_injected_scripts(html: &str) -> String {
        let html = without_injected_script(html, PREFS_SCRIPT_OPEN, PREFS_SCRIPT_CLOSE);
        let html =
            without_injected_script(&html, INITIAL_STATE_SCRIPT_OPEN, INITIAL_STATE_SCRIPT_CLOSE);
        let html = without_injected_script(
            &html,
            RENDERED_FILES_SCRIPT_OPEN,
            RENDERED_FILES_SCRIPT_CLOSE,
        );
        without_injected_script(&html, MERMAID_SHIM_SCRIPT_OPEN, MERMAID_SHIM_SCRIPT_CLOSE)
    }

    #[test]
    fn preview_injects_escaped_seeds_before_boot_and_preserves_anchor_markup() {
        let rendered = r#"<p data-anchor-idx="1">Ready</p>"#;
        let state = "{\"text\": \"</script>\u{2028}\u{2029}\"}";
        let page = render_preview_page(rendered, state, "[]", Some(r#"{"theme":"dark"}"#));
        assert_eq!(doc_content_inner(&page).trim(), rendered);
        assert!(page.contains(
            r#"window.__DISCUSS_INITIAL_STATE__ = {"text": "\u003c/script>\u2028\u2029"};"#
        ));
        for (first, second) in [
            (PREFS_SCRIPT_OPEN, THEME_BOOTSTRAP_SCRIPT_OPEN),
            (INITIAL_STATE_SCRIPT_OPEN, RENDERED_FILES_SCRIPT_OPEN),
            (RENDERED_FILES_SCRIPT_OPEN, MERMAID_SHIM_SCRIPT_OPEN),
            (MERMAID_SHIM_SCRIPT_OPEN, DOC_CONTENT_OPEN),
            (DOC_CONTENT_OPEN, "<script type=\"module\""),
        ] {
            assert!(
                page.find(first).unwrap() < page.find(second).unwrap(),
                "{first} must precede {second}"
            );
        }
        assert!(page.contains("<!-- LICENSE.siteplane-ui\nSiteplane UI License"));
        assert!(!render_preview_page(rendered, state, "[]", None).contains(PREFS_SCRIPT_OPEN));
    }

    #[test]
    fn injects_rendered_markdown_inside_doc_content() {
        let page = render_page("<h1>Injected</h1>\n<p>Body</p>\n", "{}", "[]", None);

        assert_eq!(
            doc_content_inner(&page),
            "\n<h1>Injected</h1>\n<p>Body</p>\n"
        );
    }

    #[test]
    fn seeds_initial_state_json_before_main_script() {
        let page = render_page("<p>Doc</p>", r#"{"threads":[]}"#, "[]", None);

        let state_script_start = page
            .find(INITIAL_STATE_SCRIPT_OPEN)
            .expect("state script should be present");
        let main_script_start = page
            .find(INITIAL_STATE_INSERT_BEFORE)
            .expect("main script should be present");

        assert!(state_script_start < main_script_start);
        assert!(page.contains(r#"window.__DISCUSS_INITIAL_STATE__ = {"threads":[]};"#));
    }

    #[test]
    fn seeds_prefs_before_the_pre_paint_theme_bootstrap() {
        let page = render_page("<p>Doc</p>", "{}", "[]", Some(r#"{"theme":"dark"}"#));

        let prefs_start = page
            .find(PREFS_SCRIPT_OPEN)
            .expect("prefs script should be present");
        let bootstrap_start = page
            .find(THEME_BOOTSTRAP_SCRIPT_OPEN)
            .expect("theme bootstrap should be present");

        assert!(
            prefs_start < bootstrap_start,
            "saved theme must be on the page before the pre-paint bootstrap reads it",
        );
        assert!(page.contains(r#"window.__DISCUSS_PREFS__ = {"theme":"dark"};"#));
        assert_eq!(page.matches(PREFS_SCRIPT_OPEN).count(), 1);
    }

    #[test]
    fn ui_preferences_are_written_back_to_the_cli_not_just_the_browser() {
        let page = render_page("<p>Doc</p>", "{}", "[]", None);

        // localStorage is scoped to this session's port, so the CLI is the
        // only store of UI preferences.
        assert!(page.contains("window.discussReadPref = function (key, fallback)"));
        assert!(page.contains("fetch('/api/prefs'"));
        assert!(page.contains("window.discussReadPref('theme', null)"));
        assert!(page.contains("window.discussWritePref('theme', mode)"));
        assert!(page.contains("window.discussReadPref('cmdEnterToSend', true)"));
        assert!(page.contains("window.discussWritePref('cmdEnterToSend', v)"));
        // Edit mode is remembered across launches the same way; the saved
        // value is applied on load without being written back.
        assert!(page.contains(
            "setEditMode(window.discussReadPref('editMode', false) === true, { persist: false })"
        ));
        assert!(page.contains("if (persist) window.discussWritePref('editMode', on);"));
        // No saved preferences means no seed; the page uses its defaults.
        assert!(!page.contains(PREFS_SCRIPT_OPEN));
    }

    #[test]
    fn prefs_json_is_safe_inside_script_tag() {
        let page = render_page(
            "<p>Doc</p>",
            "{}",
            "[]",
            Some(r#"{"theme":"</script><p>break</p>"}"#),
        );

        assert!(page.contains(r#"{"theme":"\u003c/script>\u003cp>break\u003c/p>"}"#));
    }

    #[test]
    fn preserves_template_markup_outside_injection_points() {
        let rendered_markdown = "<h1>Injected</h1>\n";
        let expected_without_state = inject_doc_content(TEMPLATE, rendered_markdown);
        let page = render_page(rendered_markdown, "{}", "[]", Some("{}"));

        assert_eq!(without_injected_scripts(&page), expected_without_state);
    }

    #[test]
    fn doc_content_injection_handles_empty_sections() {
        let template = r#"<main><section id="doc-content"></section><aside>keep</aside></main>"#;

        let page = inject_doc_content(template, "<p>Inserted</p>");

        assert_eq!(
            page,
            r#"<main><section id="doc-content">
<p>Inserted</p>
</section><aside>keep</aside></main>"#
        );
    }

    #[test]
    fn seeds_rendered_files_json_before_main_script() {
        let page = render_page(
            "<p>Doc</p>",
            "{}",
            r#"[{"id":"f-1","html":"<h1>hi</h1>"}]"#,
            None,
        );

        let files_script_start = page
            .find(RENDERED_FILES_SCRIPT_OPEN)
            .expect("rendered-files script should be present");
        let main_script_start = page
            .find(INITIAL_STATE_INSERT_BEFORE)
            .expect("main script should be present");

        assert!(files_script_start < main_script_start);
        assert!(page.contains(
            r#"window.__DISCUSS_RENDERED_FILES__ = [{"id":"f-1","html":"\u003ch1>hi\u003c/h1>"}];"#
        ));
        assert_eq!(page.matches(RENDERED_FILES_SCRIPT_OPEN).count(), 1);
    }

    #[test]
    fn initial_state_json_is_safe_inside_script_tag() {
        let page = render_page(
            "<p>Doc</p>",
            r#"{"text":"</script><p>break</p>"}"#,
            "[]",
            None,
        );

        assert!(page.contains(r#"{"text":"\u003c/script>\u003cp>break\u003c/p>"}"#));
        assert_eq!(page.matches(INITIAL_STATE_SCRIPT_OPEN).count(), 1);
    }

    #[test]
    fn bundled_template_wires_prism_for_syntax_highlighting() {
        let page = render_page("<p>Doc</p>", "{}", "[]", None);

        assert!(page.contains("https://unpkg.com/prismjs@1.30.0/themes/prism.min.css"));
        assert!(page.contains("https://unpkg.com/prismjs@1.30.0/themes/prism-tomorrow.min.css"));
        assert!(page.contains(
            "https://unpkg.com/prismjs@1.30.0/plugins/diff-highlight/prism-diff-highlight.min.css"
        ));
        assert!(page.contains(
            "https://unpkg.com/prismjs@1.30.0/plugins/line-numbers/prism-line-numbers.min.css"
        ));
        assert!(page.contains("https://unpkg.com/prismjs@1.30.0/components/prism-core.min.js"));
        assert!(page.contains(
            "https://unpkg.com/prismjs@1.30.0/plugins/autoloader/prism-autoloader.min.js"
        ));
        assert!(page.contains("Prism.plugins.autoloader.languages_path"));
        assert!(page.contains("window.Prism.manual = true"));
        assert!(page.contains("function highlightCodeBlocks()"));
        assert!(page.contains("Prism.highlightElement(code)"));
        assert!(page.contains("pre.classList.add('line-numbers')"));
    }

    #[test]
    fn offline_demo_page_removes_every_public_prism_request() {
        let normal = render_page("<p>Doc</p>", "{}", "[]", None);
        let offline = without_external_prism_assets(normal);

        assert!(!offline.contains("https://unpkg.com"));
        assert!(offline.contains("function applyPlainDiffColors"));
        assert!(offline.contains("id=\"discuss-mermaid-shim\""));
        assert!(offline.contains("window.__DISCUSS_INITIAL_STATE__"));
    }

    #[test]
    fn bundled_template_skips_prism_for_mermaid_blocks() {
        let page = render_page("<p>Doc</p>", "{}", "[]", None);

        assert!(page.contains("function isMermaidPre(pre)"));
        assert!(page.contains("language-mermaid"));
        assert!(page.contains("if (isMermaidPre(pre)) return;"));
        assert!(page.contains(".mermaid-block"));
        assert!(page.contains(".mermaid-error"));
    }

    #[test]
    fn bundled_template_includes_theme_toggle_with_system_default() {
        let page = render_page("<p>Doc</p>", "{}", "[]", None);

        assert!(page.contains(r#"id="theme-toggle""#));
        assert!(page.contains("theme-icon-system"));
        assert!(page.contains("theme-icon-light"));
        assert!(page.contains("theme-icon-dark"));
        assert!(page.contains("function applyThemeMode(mode)"));
        assert!(page.contains("function initThemeToggle()"));
        assert!(page.contains("'(prefers-color-scheme: dark)'"));
        assert!(page.contains(r#"html[data-theme="dark"]"#));
        assert!(page.contains("link[data-prism-theme]"));

        let bootstrap_script = page
            .find("id=\"discuss-theme-bootstrap\"")
            .expect("pre-paint theme bootstrap script should be present");
        let body_open = page.find("<body>").expect("body open");
        assert!(
            bootstrap_script < body_open,
            "theme bootstrap must run before body paint",
        );
    }

    #[test]
    fn injects_mermaid_shim_before_main_script() {
        let page = render_page(
            "<pre><code class=\"language-mermaid\">flowchart TD</code></pre>",
            "{}",
            "[]",
            None,
        );

        let shim_script_start = page
            .find(MERMAID_SHIM_SCRIPT_OPEN)
            .expect("mermaid shim script should be present");
        let main_script_start = page
            .find(INITIAL_STATE_INSERT_BEFORE)
            .expect("main script should be present");

        assert!(shim_script_start < main_script_start);
        assert!(page.contains("pre > code.language-mermaid"));
        assert!(page.contains("/assets/mermaid.min.js"));
    }

    #[test]
    fn bundled_template_wires_html_prototype_inspection() {
        let page = render_page(
            r#"<div class="html-review"><iframe class="prototype-frame" sandbox="allow-scripts allow-same-origin"></iframe></div>"#,
            "{}",
            "[]",
            None,
        );

        assert!(page.contains(r#"id="mode-menu-toggle""#));
        assert!(page.contains("['Comment', 'Interact']"));
        assert!(page.contains("discuss:set-inspect"));
        assert!(page.contains("discuss:element-selected"));
        assert!(page.contains("discuss:resolve-anchors"));
        assert!(page.contains("function prototypeOrigin(frame)"));
        assert!(page.contains("event.source !== frame.contentWindow || event.origin !== origin"));
        assert!(page.contains("discuss:route-changed"));
        assert!(page.contains("discuss:external-navigation"));
        assert!(page.contains("function openHtmlThreadEditor(selection)"));
        assert!(page.contains("function adoptFileList(files)"));
        assert!(page.contains("case 'file.added':"));
        assert!(page.contains("postToPrototype('discuss:check-anchor'"));
        assert!(page.contains("function markHtmlFrameStale(fileId)"));
        assert!(page.contains("frame.setAttribute('sandbox', 'allow-scripts allow-same-origin')"));
        assert!(page.contains("${escapeHtml(rangeLabel)}"));
        assert!(page.contains("elementAnchor"));
        assert!(page.contains("sandbox=\"allow-scripts allow-same-origin\""));
    }

    #[test]
    fn bundled_template_hydrates_state_from_seed_or_api() {
        let page = render_page("<p>Doc</p>", r#"{"threads":[]}"#, "[]", None);

        let seed_check = page
            .find("if (stateSeed)")
            .expect("template should prefer server-rendered state seed");
        let api_fetch = page
            .find("fetch('/api/state'")
            .expect("template should fall back to GET /api/state");

        assert!(seed_check < api_fetch);
        assert!(page.contains("function normalizeState(raw)"));
        assert!(page.contains("raw.threads"));
        assert!(page.contains("raw.replies"));
        assert!(page.contains("draft.updatedAt"));
        // Browser storage is scoped to one session's port, so the page keeps
        // nothing there: review state flows through the server, and UI
        // preferences through `/api/prefs`.
        assert!(!page.contains("localStorage"));
    }

    #[test]
    fn bundled_template_does_not_resegment_markdown_anchors() {
        let page = render_page("<p data-anchor-idx=\"1\">Doc</p>", "{}", "[]", None);

        assert!(!page.contains("COMMENTABLE_SELECTOR"));
        assert!(!page.contains("assignAnchorIndices"));
        assert!(!page.contains("setAttribute('data-anchor-idx'"));
        assert!(page.contains("<p data-anchor-idx=\"1\">Doc</p>"));
    }

    #[test]
    fn bundled_template_has_accessible_collapsible_file_sidebar() {
        let page = render_page("<p>Doc</p>", "{}", "[]", None);

        // Toggle markup + accessibility wiring.
        assert!(page.contains("file-sidebar-toggle"));
        assert!(page.contains("toggle.setAttribute('aria-controls', 'file-sidebar')"));
        assert!(
            page.contains("toggle.setAttribute('aria-expanded', collapsed ? 'false' : 'true')")
        );
        assert!(page.contains("'Expand file list'"));
        assert!(page.contains("'Collapse file list'"));
        // Sighted mouse users get the same hover affordance as AT users.
        assert!(page.contains("toggle.title = label"));
        // aria-label overrides button content for assistive tech, so the whole
        // accessible name is composed: path, plus the file kind (the icon is
        // aria-hidden and the .file-kind tag is hidden in the collapsed rail),
        // plus the open-thread count whenever the badges refresh.
        assert!(page.contains("item.dataset.a11yBase"));
        assert!(page.contains("item.setAttribute('aria-label', item.dataset.a11yBase)"));
        assert!(page.contains("file.kind !== 'markdown' ? `${path}, ${file.kind}` : path"));
        assert!(page.contains("${open} open thread"));

        // Collapsed rail width sits in the required 48-52px range via one var.
        assert!(page.contains("body.multi-file.files-collapsed { --files-w: 50px; }"));

        // Per-kind icons for markdown, diff, image, and HTML files.
        assert!(page.contains("const FILE_KIND_ICONS"));
        for kind in ["markdown", "diff", "image", "html"] {
            assert!(
                page.contains(&format!("{kind}: '<")),
                "expected an icon for kind {kind}"
            );
        }
        assert!(page.contains("file-icon file-icon-"));
        assert!(page.contains("svg.setAttribute('aria-hidden', 'true')"));

        // Compact open-thread badge survives collapse.
        assert!(page.contains("body.files-collapsed .file-item .file-count"));

        // Open thread cards are positioned in pixels and a class toggle fires
        // no resize event, so the toggle must reposition them explicitly.
        // (Markers, minimap, and image pins re-anchor from CSS on their own.)
        let toggle_setup = page
            .find("toggle.className = 'file-sidebar-toggle'")
            .expect("sidebar toggle construction");
        let toggle_handler = page[toggle_setup..]
            .find("toggle.addEventListener('click'")
            .expect("sidebar toggle click handler")
            + toggle_setup;
        let reposition = page[toggle_handler..]
            .find("scheduleReposition();")
            .expect("toggle handler must reschedule repositioning");
        assert!(
            reposition < 1000,
            "scheduleReposition should be inside the toggle handler"
        );
    }

    #[test]
    fn bundled_template_groups_files_into_collapsible_folder_tree() {
        let page = render_page("<p>Doc</p>", "{}", "[]", None);

        assert!(page.contains("function buildFileTree(files)"));
        assert!(page.contains("function appendFileTree(container, node)"));
        assert!(page.contains("details.className = 'file-folder'"));
        assert!(page.contains("details.open = true"));
        assert!(page.contains("children.className = 'file-folder-children'"));
        assert!(page.contains("summary.setAttribute('aria-label', summary.dataset.a11yBase)"));
        assert!(page.contains("if (parent.matches('details.file-folder')) parent.open = true"));
        assert!(page.contains("body.files-collapsed .file-folder > summary { display: none; }"));
        assert!(page.contains("display: contents !important"));
    }

    #[test]
    fn bundled_template_tracks_viewed_pr_files_and_advances() {
        let page = render_page("<p>Doc</p>", "{}", "[]", None);

        assert!(page.contains("viewedFiles: Array.isArray(rawSession.viewedFiles)"));
        assert!(page.contains("function installPrFileViewedControl()"));
        assert!(page.contains("checkbox.type = 'checkbox'"));
        assert!(page.contains("text.textContent = 'Viewed'"));
        assert!(page.contains("function nextUnviewedPrFileId(fileId)"));
        assert!(page.contains("document.querySelectorAll('#file-sidebar .file-item')"));
        assert!(page.contains("const start = orderedIds.indexOf(String(fileId))"));
        assert!(page.contains("candidate?.kind === 'diff' && !prViewedFile(candidate.id)"));
        assert!(page.contains("/api/pr/files/${encodeURIComponent(fileId)}/viewed"));
        assert!(page.contains("async function animateDiffHeaderIntoFileList(fileId)"));
        assert!(page.contains("'(prefers-reduced-motion: reduce)'"));
        assert!(page.contains("ghost.className = 'diff-file-close-ghost'"));
        assert!(page.contains("await animateDiffHeaderIntoFileList(fileId)"));
        assert!(page.contains("switchToFile(nextFileId)"));
        assert!(page.contains("'pr.file.viewed'"));
        assert!(page.contains("'pr.file.unviewed'"));
        assert!(page.contains("className = 'file-viewed-marker'"));
        assert!(page.contains(
            "Viewed ${viewed.viewedAt || ''} at ${String(viewed.headSha || '').slice(0, 12)}"
        ));
        assert!(!page.contains("file-viewed-marker-check"));
    }

    #[test]
    fn bundled_template_moves_diff_counts_into_file_header() {
        let page = render_page("<p>Doc</p>", "{}", "[]", None);

        assert!(page.contains("stats.className = 'diff-file-stats'"));
        assert!(page.contains("metadataText.match(/^\\+(\\d+)\\s+[−-](\\d+)"));
        assert!(page.contains("additions.className = 'diff-file-additions'"));
        assert!(page.contains("deletions.className = 'diff-file-deletions'"));
        assert!(page.contains("heading.appendChild(stats)"));
        assert!(page.contains("if (metadata) metadata.remove()"));
        assert!(page.contains("heading.dataset.diffMetadata"));
        assert!(page.contains(".diff-file-actions, .diff-file-stats"));
    }

    #[test]
    fn bundled_template_uses_explicit_whole_file_comment_control() {
        let page = render_page("<p>Doc</p>", "{}", "[]", None);

        assert!(page.contains("comment.className = 'diff-file-comment'"));
        assert!(page.contains(
            "comment.title = 'Start a thread on the file itself, not a particular line'"
        ));
        assert!(page.contains("body.diff-file #doc-content > h3 {"));
        assert!(page.contains("position: sticky;"));
        assert!(page.contains("openNewThreadEditor(anchor, anchor)"));
        assert!(page.contains("if (e.target.closest('.diff-file-actions')) return;"));
        assert!(page.contains("const isDiffFileHeader = fileKind() === 'diff'"));
        assert!(page.contains("if (isDiffFileHeader) return;"));
        assert!(page.contains("body.diff-file #doc-content > h3[data-anchor-idx]:hover"));
        assert!(page.contains("outline: none;"));
    }

    #[test]
    fn bundled_template_has_self_contained_github_diff_colors() {
        let page = render_page("<p>Doc</p>", "{}", "[]", None);

        for token in [
            "--diff-file-header-bg",
            "--diff-hunk-bg",
            "--diff-hunk-ink",
            "--diff-add-bg",
            "--diff-add-ink",
            "--diff-delete-bg",
            "--diff-delete-ink",
        ] {
            assert!(
                page.matches(token).count() >= 3,
                "missing themed diff token {token}"
            );
        }
        assert!(
            page.contains("document.body.classList.toggle('diff-file', fileKind() === 'diff')")
        );
        assert!(page.contains("body.diff-file #doc-content > h3"));
        assert!(page.contains(".token.coord"));
        assert!(page.contains(".token.inserted-sign"));
        assert!(page.contains(".token.deleted-sign"));
        assert!(page.contains("function applyPlainDiffColors(code)"));
        assert!(page.contains("line.startsWith('@@') ? 'diff-line-hunk'"));
        assert!(page.contains("applyPlainDiffColors(env.element);"));
    }

    #[test]
    fn file_sidebar_collapse_pref_defaults_to_expanded_and_saves_through_prefs() {
        let page = render_page("<p>Doc</p>", "{}", "[]", None);

        // Unset reads as expanded: the first-run default.
        assert!(page.contains("window.discussReadPref('filesCollapsed', false) === true"));
        assert!(page.contains("window.discussWritePref('filesCollapsed', collapsed)"));
    }

    #[test]
    fn bundled_template_groups_header_brand_and_review_status_controls() {
        let page = render_page("<p>Doc</p>", r#"{"threads":[]}"#, "[]", None);
        let header = page
            .split_once("<header>")
            .unwrap()
            .1
            .split_once("</header>")
            .unwrap()
            .0;

        let (brand, after_github) = header.split_once("id=\"github-link\"").unwrap();
        assert!(brand.trim_start().starts_with("<h1>Discuss</h1>"));
        assert!(brand.trim_end().ends_with("<a class=\"header-icon-link\""));
        assert!(after_github.contains("aria-label=\"View source on GitHub\""));
        assert!(after_github.contains("id=\"header-version\""));
        assert!(header.contains(
            "<div class=\"meta\" id=\"meta-status\">Loading…</div>\n  <span class=\"agent-status\" id=\"agent-status\" role=\"status\" aria-live=\"polite\" hidden></span>\n  <span class=\"thread-summary\" id=\"thread-summary-wrap\">"
        ));
        assert!(header.contains("</span>\n  <span class=\"done-control\" id=\"done-control\">"));
        let meta = header.find("id=\"meta-status\"").unwrap();
        let agent = header.find("id=\"agent-status\"").unwrap();
        let summary = header.find("id=\"thread-summary-wrap\"").unwrap();
        let done = header.find("id=\"done-control\"").unwrap();
        assert!(meta < agent && agent < summary && summary < done);
        assert_eq!(header.matches("id=\"github-link\"").count(), 1);
    }

    #[test]
    fn bundled_template_has_local_controls_and_demo_strip() {
        let page = render_page("<p>Doc</p>", r#"{"threads":[]}"#, "[]", None);
        assert!(page.contains("id=\"demo-strip\""));
        assert!(page.contains("id=\"settings-modal\""));
        assert!(page.contains("Review changes before applying"));
        assert!(page.contains("id=\"fold-sections-toggle\" type=\"checkbox\""));
        assert!(page.contains("Collapsible sections"));
        assert!(!page.contains("id=\"document-menu\""));
        assert!(page.contains("Expand all threads"));
        assert!(page.contains("Request rewrite…"));
        assert!(page.contains("className = 'inline-block-edit'"));
        assert!(!page.contains("Ask Claude"));
    }

    #[test]
    fn bundled_template_links_thread_summary_to_thread_cards() {
        let page = render_page("<p>Doc</p>", r#"{"threads":[]}"#, "[]", None);

        assert!(page.contains("class=\"toggle thread-summary-toggle\""));
        assert!(page.contains("function threadSummaryEntries(state)"));
        assert!(page.contains("function jumpToThread(threadId, fileId)"));
        assert!(page.contains("jumpToThread(threadId, fileId)"));
        assert!(page.contains("openThread(thread)"));
    }

    #[test]
    fn bundled_template_supports_image_pin_threads() {
        let page = render_page("<p>Doc</p>", r#"{"threads":[]}"#, "[]", None);

        assert!(page.contains("function normalizeImageAnchor(raw)"));
        assert!(page.contains("function openImagePinEditor(imageAnchor)"));
        assert!(page.contains("imageAnchor: { ...imageAnchor }"));
        assert!(page.contains("function renderImagePins(state)"));
        assert!(page.contains("className = 'image-pin-marker'"));
        assert!(page.contains("className = 'image-region'"));
        assert!(page.contains("xEndPct"));
        assert!(page.contains("image.addEventListener('pointercancel', clearSelection)"));
        assert!(page.contains("cancelImageSelection = clearSelection"));
        assert!(page.contains("`📍 Pin ${t.anchorStart}`"));
    }

    #[test]
    fn bundled_template_sends_thread_mutations_to_rest_api() {
        let page = render_page("<p>Doc</p>", r#"{"threads":[]}"#, "[]", None);

        assert!(page.contains("await apiJson('/api/threads'"));
        assert!(page.contains("await apiJson(threadApiPath(threadId, '/replies')"));
        assert!(page.contains("await apiJson(threadApiPath(threadId, '/resolve')"));
        assert!(page.contains("await apiJson(threadApiPath(threadId, '/unresolve')"));
        assert!(page.contains("await apiJson(threadApiPath(threadId), { method: 'DELETE' })"));
        assert!(!page.contains("delete-comment"));
        assert!(!page.contains("s.followups[tid].splice"));
    }

    #[test]
    fn bundled_template_sends_draft_mutations_to_rest_api() {
        let page = render_page("<p>Doc</p>", r#"{"threads":[]}"#, "[]", None);

        assert!(page.contains("function persistNewThreadDraft"));
        assert!(page.contains("function queueDraftRequest"));
        assert!(page.contains("apiJson('/api/drafts/new-thread'"));
        assert!(page.contains("method: 'DELETE', body: { fileId, anchorStart, anchorEnd }"));
        assert!(page.contains("function persistFollowupDraft"));
        assert!(page.contains("apiJson('/api/drafts/followup'"));
        assert!(page.contains("method: 'DELETE', body: { threadId }"));
        assert!(!page.contains("saveState(s);"));
    }

    #[test]
    fn bundled_template_surfaces_rest_mutation_failures_inline() {
        let page = render_page("<p>Doc</p>", r#"{"threads":[]}"#, "[]", None);

        assert!(page.contains(".mutation-error"));
        assert!(page.contains("function showMutationError"));
        assert!(page.contains("button.textContent = 'Retry'"));
        assert!(page.contains("showMutationError(followup, \"couldn't save"));
        assert!(page.contains("showMutationError(followup, \"couldn't resolve"));
        assert!(page.contains("showMutationError(restored, \"couldn't delete"));
        assert!(page.contains("showMutationError(newThreadEditor, \"couldn't save"));
        assert!(page.contains("function showDraftMutationError"));
        assert!(page.contains("\"couldn't save draft"));
        assert!(page.contains("\"couldn't clear draft"));
        assert!(!page.contains("alert("));
    }

    #[test]
    fn bundled_template_opens_event_socket_and_applies_incremental_events() {
        let page = render_page("<p>Doc</p>", r#"{"threads":[]}"#, "[]", None);

        assert!(page.contains("new WebSocket(eventSocketUrl())"));
        assert!(page.contains("`${scheme}//${window.location.host}/api/ws`"));
        assert!(page.contains("if (kind === 'stream.sync') {"));
        assert!(page.contains("'thread.created'"));
        assert!(page.contains("'thread.deleted'"));
        assert!(page.contains("'thread.resolved'"));
        assert!(page.contains("'thread.unresolved'"));
        assert!(page.contains("'reply.added'"));
        assert!(page.contains("'take.added'"));
        assert!(page.contains("'draft.updated'"));
        assert!(page.contains("'draft.cleared'"));
        assert!(page.contains("function applyServerEvent(kind, payload)"));
        assert!(page.contains("function scheduleEventReconnect()"));
        assert!(page.contains("refreshAllThreadsFromState()"));
        assert!(page.contains("refreshThreadFromState(reply.threadId)"));
    }

    #[test]
    fn bundled_template_wires_ephemeral_thread_activity_and_attributed_resolution() {
        let page = render_page("<p>Doc</p>", r#"{"threads":[]}"#, "[]", None);

        assert!(page.contains("'thread.activity'"));
        assert!(page.contains("function applyThreadActivityEvent(payload)"));
        assert!(page.contains("function clearAllThreadActivity()"));
        assert!(page.contains("clearThreadActivity(take.threadId)"));
        assert!(!page.contains("clearThreadActivity(reply.threadId)"));
        assert!(page.contains("clearThreadActivity(threadId)"));
        assert!(page.contains("clearAllThreadActivity();"));
        assert!(page.contains("prefers-reduced-motion: reduce"));
        assert!(page.contains("role', 'status'"));
        assert!(page.contains("r.resolvedBy === 'agent'"));
        assert!(page.contains("body: { decision: decision || null, resolvedBy: 'user' }"));
    }

    #[test]
    fn bundled_template_uses_the_event_socket_for_liveness() {
        let page = render_page("<p>Doc</p>", r#"{"threads":[]}"#, "[]", None);

        // The open socket is the liveness signal; the page sends no
        // heartbeat requests and does not use the agent-facing SSE stream.
        assert!(!page.contains("/api/heartbeat"));
        assert!(!page.contains("EventSource"));
        assert!(page.contains("window.addEventListener('beforeunload', stopEventStream)"));

        let complete = page
            .find("function markReviewComplete(")
            .expect("template should define markReviewComplete");
        assert!(page[complete..].contains("stopEventStream();"));
    }

    #[test]
    fn bundled_template_interleaves_takes_and_replies_chronologically() {
        let page = render_page("<p>Doc</p>", r#"{"threads":[]}"#, "[]", None);

        assert!(page.contains("return sortCommentsByCreatedAt(items);"));
        assert!(page.contains("function sortCommentsByCreatedAt(items)"));
        assert!(page.contains("function commentTimestamp(item)"));
        assert!(page.contains(r#".user-comment[data-kind="take"]"#));
        assert!(page.contains("const metaPrefix = it.kind === 'take' ? 'Agent take"));
    }

    #[test]
    fn bundled_template_marks_thread_contributor_state() {
        let page = render_page("<p>Doc</p>", r#"{"threads":[]}"#, "[]", None);

        assert!(page.contains(".thread-marker.kind-mixed"));
        assert!(page.contains("function markerKindForThread(state, threadId, prep)"));
        assert!(page.contains("if (hasTake && hasReply) return 'mixed';"));
        assert!(page.contains("if (hasTake) return 'pending';"));
        assert!(page.contains("function latestContributorForThread(state, threadId, prep)"));
        assert!(page.contains("latest: ${latestContributorForThread(state, tid, prep)}"));
    }

    #[test]
    fn bundled_template_has_accessible_pr_publication_dialog_and_endpoints() {
        let page = render_page("<p>Doc</p>", r#"{"threads":[]}"#, "[]", None);

        assert!(page.contains(r#"id="pr-modal" hidden"#));
        assert!(
            page.contains(r#"role="dialog" aria-modal="true" aria-labelledby="pr-dialog-title""#)
        );
        assert!(page.contains(r#"id="pr-dialog-status" role="status" aria-live="polite""#));
        assert!(page.contains("function prModalFocusableControls()"));
        assert!(page.contains("if (event.key !== 'Tab') return;"));
        assert!(
            page.contains("if (prModalState.view === 'publishing' || prModalState.busy) return;")
        );

        for endpoint in [
            "/api/pr/prepare",
            "/api/pr/draft",
            "/api/pr/confirm",
            "/api/pr/cancel",
            "/api/pr/publish",
        ] {
            assert!(page.contains(endpoint), "missing PR endpoint {endpoint}");
        }
        assert!(page.contains("if (prSession.phase === 'reviewing') preparePrDraft();"));
        assert!(page.contains("btn.textContent = loading ? 'Importing PR…' : 'Finish review…';"));
    }

    #[test]
    fn bundled_template_exposes_demo_scenarios_and_labels_local_pr_simulation() {
        let page = render_page("<p>Doc</p>", r#"{"threads":[]}"#, "[]", None);

        assert!(page.contains(
            r#"<select class="demo-scenarios" id="demo-scenarios" aria-label="Demo scenario""#
        ));
        assert!(page.contains("state.demoScenarios = Array.isArray(raw.demoScenarios)"));
        assert!(page.contains("function renderDemoScenarios()"));
        assert!(page.contains("option.selected = scenario.active"));
        assert!(page.contains("window.location.href = select.value"));
        assert!(page.contains("OK — Simulate locally"));
        assert!(page.contains("No GitHub command or publication request can run"));
        assert!(page.contains("Nothing was sent to GitHub"));
        assert!(page.contains("if (!loadState().prSession?.demo)"));
    }

    #[test]
    fn bundled_template_edits_every_pr_item_and_previews_raw_gfm_first() {
        let page = render_page("<p>Doc</p>", r#"{"threads":[]}"#, "[]", None);

        assert!(page.contains("include.checked = item.include === true;"));
        assert!(
            page.contains(
                "include.disabled = item.publishable === false || item.completed === true;"
            )
        );
        assert!(page.contains(
            "include: card.querySelector('.pr-item-include-checkbox')?.checked === true"
        ));
        assert!(page.contains("items: itemCards.map(card => ({"));
        assert!(page.contains("AI-generated review summary"));
        assert!(page.contains("New review comment"));
        assert!(page.contains("Reply to existing review thread"));
        assert!(page.contains("Will not publish"));
        assert!(page.contains("Approximate target:"));

        let raw_preview = page
            .find("raw.className = 'pr-preview-raw'")
            .expect("raw GFM preview");
        let rendered_preview = page
            .find("rendered.className = 'pr-preview-rendered'")
            .expect("rendered GFM preview");
        assert!(
            raw_preview < rendered_preview,
            "raw GFM must be shown first"
        );
        assert!(page.contains("raw.textContent = confirmation.previewGfm"));
        assert!(page.contains("setSafePreviewHtml(renderedContent, confirmation.previewHtml)"));
        assert!(page.contains("template.content.querySelectorAll('script, iframe, object, embed"));
    }

    #[test]
    fn bundled_template_hydrates_pr_and_imported_prepopulated_threads_and_handles_pr_sse() {
        let page = render_page("<p>Doc</p>", r#"{"threads":[]}"#, "[]", None);

        assert!(page.contains("state.prSession = normalizePrSession(raw.prSession);"));
        assert!(page.contains("function syncPrepopulatedFromState(state)"));
        assert!(page.contains("thread.kind !== 'prepopulated'"));
        assert!(page.contains("userComment: thread.text || thread.snippet || ''"));
        assert!(page.contains("lineRange: normalizeLineRange(thread.lineRange)"));
        assert!(page.contains("!scriptPrepopulatedIds.has(thread.id)"));
        assert!(page.contains("(userThread && userThread.lineRange) || (data && data.lineRange)"));
        assert!(page.contains("userThreads.concat(prepopulated.map(thread => ({"));

        for kind in [
            "'pr.imported'",
            "'pr.draft.ready'",
            "'pr.publication.failed'",
            "'pr.publication.succeeded'",
        ] {
            assert!(page.contains(kind), "missing event kind {kind}");
        }
        assert!(page.contains("loadState().prSession?.phase === 'loading'"));
        assert!(page.contains("window.location.reload();"));
        assert!(page.contains("markReviewComplete({"));
        assert!(page.contains(
            "socket.onopen = () => { eventReconnectDelay = EVENT_RECONNECT_DELAY_MS; reconcilePrSessionFromServer(); if (!isSharedSession()) { refreshAgentStatuses(); loadProposals(); } };"
        ));
        assert!(
            page.contains("if (localSession.phase === 'loading' && remote.phase !== 'loading')")
        );
        assert!(page.contains("await apiJson('/api/pr/cancel', { body: { mode: 'review' } });"));
    }

    #[test]
    fn bundled_template_finishes_session_through_done_api() {
        let page = render_page("<p>Doc</p>", r#"{"threads":[]}"#, "[]", None);

        assert!(page.contains(">Finish review</button>"));
        assert!(page.contains("You can close this tab."));
        assert!(page.contains("await apiJson('/api/done')"));
        assert!(page.contains("function markReviewComplete()"));
        assert!(page.contains("reviewComplete = true;"));
        assert!(page.contains("if (reviewComplete) return;"));
        assert!(page.contains("document.body.classList.add('review-complete')"));
        assert!(page.contains("showMutationError(doneControl, \"couldn't finish"));
        assert!(!page.contains("window.prompt"));
        assert!(!page.contains("function buildCopyText"));
    }

    #[test]
    fn bundled_template_shows_version_history_and_update_copy() {
        let page = render_page("<p>Doc</p>", r#"{"threads":[]}"#, "[]", None);

        assert!(page.contains("<h1>Discuss</h1>"));
        assert!(!page.contains("Contextual Discussion"));
        assert!(page.contains("id=\"header-version\""));
        assert!(page.contains("fetch('/api/version'"));
        assert!(page.contains("const UPDATE_COMMAND = 'discuss update -y';"));
        assert!(page.contains("What’s new since v${info.current}"));
        assert!(page.contains("(info.releases || []).forEach"));
        assert!(page.contains("copyTextToClipboard(UPDATE_COMMAND)"));
    }
}
