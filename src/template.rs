use std::borrow::Cow;

use crate::assets;

const TEMPLATE: &str = include_str!("../assets/ui/index.html");
const DOC_CONTENT_OPEN: &str = "<section id=\"doc-content\">";
const DOC_CONTENT_CLOSE: &str = "</section>";
const INITIAL_STATE_SCRIPT_OPEN: &str = "<script id=\"discuss-initial-state\">";
const INITIAL_STATE_SCRIPT_CLOSE: &str = "</script>";
const PREFS_SCRIPT_OPEN: &str = "<script id=\"discuss-prefs\">";
const PREFS_SCRIPT_CLOSE: &str = "</script>";
#[cfg(test)]
const THEME_BOOTSTRAP_SCRIPT_OPEN: &str = "<script id=\"discuss-theme-bootstrap\">";
const MERMAID_SHIM_SCRIPT_OPEN: &str = "<script id=\"discuss-mermaid-shim\">";
const MERMAID_SHIM_SCRIPT_CLOSE: &str = "</script>";
const RENDERED_FILES_SCRIPT_OPEN: &str = "<script id=\"discuss-rendered-files\">";
const RENDERED_FILES_SCRIPT_CLOSE: &str = "</script>";

/// Fill only the checked markers in the precompiled shell, never text from a rendered file.
/// Preferences precede the pre-paint theme bootstrap; all other seeds precede app boot.
pub fn render_page(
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
        TEMPLATE.len()
            + seeds
                .iter()
                .map(|(_, _, body)| body.as_ref().map_or(0, |text| text.len()))
                .sum::<usize>(),
    );
    let mut template = TEMPLATE;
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

fn js_safe_json(json: &str) -> String {
    json.replace('<', "\\u003c")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_are_script_safe_and_ordered_before_boot() {
        let rendered = r#"<p data-anchor-idx="1">Ready</p>"#;
        let state = "{\"text\": \"</script>\u{2028}\u{2029}\"}";
        let files = r#"[{"html":"<h1>Hi</h1>"}]"#;
        let page = render_page(rendered, state, files, Some(r#"{"theme":"</script>"}"#));
        let doc_start = page.find(DOC_CONTENT_OPEN).expect("doc section") + DOC_CONTENT_OPEN.len();
        let doc_end = page[doc_start..].find(DOC_CONTENT_CLOSE).unwrap() + doc_start;
        assert_eq!(page[doc_start..doc_end].trim(), rendered);
        assert!(page.contains(
            r#"window.__DISCUSS_INITIAL_STATE__ = {"text": "\u003c/script>\u2028\u2029"};"#
        ));
        assert!(page.contains(
            r#"window.__DISCUSS_RENDERED_FILES__ = [{"html":"\u003ch1>Hi\u003c/h1>"}];"#
        ));
        assert!(page.contains(r#"window.__DISCUSS_PREFS__ = {"theme":"\u003c/script>"};"#));
        assert_eq!(page.matches(INITIAL_STATE_SCRIPT_OPEN).count(), 1);
        assert_eq!(page.matches(RENDERED_FILES_SCRIPT_OPEN).count(), 1);
        assert_eq!(page.matches(MERMAID_SHIM_SCRIPT_OPEN).count(), 1);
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
        assert!(!render_page(rendered, state, files, None).contains(PREFS_SCRIPT_OPEN));
    }

    #[test]
    fn shell_is_prebuilt_and_self_contained() {
        let page = render_page("<p>Doc</p>", "{}", "[]", None);
        assert!(page.contains("<!-- LICENSE.siteplane-ui\nSiteplane UI License"));
        assert!(page.contains("<style rel=\"stylesheet\""));
        assert!(page.contains("<script type=\"module\""));
        assert!(!page.contains("https://unpkg.com/prismjs@"));
        assert!(!page.contains("<script type=\"module\" crossorigin src="));
        assert!(page.contains(assets::mermaid_shim_js()));
    }
}
