pub const MERMAID_JS: &str = include_str!("../assets/mermaid.min.js");
pub const MERMAID_SHIM_JS: &str = include_str!("../assets/mermaid-shim.js");
pub const DISCUSS_INSPECT_JS: &str = include_str!("../assets/discuss-inspect.js");
/// Cache-busted inspector URL path. Every page that injects the inspector
/// (static prototypes and the live proxy) uses this one value; bump it when
/// `assets/discuss-inspect.js` changes.
pub const DISCUSS_INSPECT_PATH: &str = "/assets/discuss-inspect.js?v=6";

/// Insert the inspector `<script>` before the last `</body>`, or append it
/// when there is none. Static prototypes and the live proxy both inject
/// through here so the tag and placement rules stay identical. `origin` is
/// prefixed to the script URL (empty for same-origin pages); `attributes` are
/// already-escaped `name="value"` pairs.
pub(crate) fn inject_inspector_script(html: &mut String, origin: &str, attributes: &str) {
    let script = format!("<script src=\"{origin}{DISCUSS_INSPECT_PATH}\" {attributes}></script>");
    let lower = html.to_ascii_lowercase();
    if let Some(body_end) = lower.rfind("</body>") {
        html.insert_str(body_end, &script);
    } else {
        html.push_str(&script);
    }
}

pub fn mermaid_js() -> &'static str {
    MERMAID_JS
}

pub fn mermaid_shim_js() -> &'static str {
    MERMAID_SHIM_JS
}

pub fn discuss_inspect_js() -> &'static str {
    DISCUSS_INSPECT_JS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shim_references_mermaid_selector_and_bundled_asset_path() {
        assert!(mermaid_shim_js().contains("pre > code.language-mermaid"));
        assert!(mermaid_shim_js().contains("/assets/mermaid.min.js"));
    }

    #[test]
    fn shim_loads_mermaid_only_after_finding_blocks() {
        let shim = mermaid_shim_js();
        // The loader must be gated on actually finding mermaid blocks — either
        // at page load or when a live source update introduces new ones.
        let loader_def = shim
            .find("function ensureLoadedThenRender()")
            .expect("lazy loader");
        let script_create = shim
            .find("document.createElement('script')")
            .expect("script creation");
        assert!(
            loader_def < script_create,
            "script creation lives inside the lazy loader"
        );
        assert!(shim.contains("if (markBlocks().length) ensureLoadedThenRender();"));
        assert!(shim.contains("window.__discussRenderMermaid"));
    }

    #[test]
    fn inspector_asset_is_bundled_with_namespaced_messages() {
        let inspector = discuss_inspect_js();
        assert!(inspector.contains("discuss:ready"));
        assert!(inspector.contains("discuss:element-selected"));
        assert!(inspector.contains("discuss:resolve-anchors"));
        assert!(inspector.contains("discussParentOrigin"));
        assert!(inspector.contains("event.origin !== parentOrigin"));
        assert!(inspector.contains("discuss:route-changed"));
        assert!(inspector.contains("accessibleName"));
        assert!(inspector.contains("attachShadow({ mode: 'closed' })"));
    }

    #[test]
    fn mermaid_asset_is_bundled_and_within_size_budget() {
        assert!(mermaid_js().contains("mermaidAPI"));
        assert!(mermaid_js().contains("THIRD_PARTY_NOTICES"));
        // The full upstream browser build is about 5.5 MiB as of 12.4.1.
        // It ships separately from the seeded HTML and only loads for diagrams.
        assert!(mermaid_js().len() < 6 * 1024 * 1024);
    }

    #[test]
    fn shim_uses_modern_mermaid_api_and_loose_security() {
        let shim = mermaid_shim_js();
        assert!(shim.contains("startOnLoad: false"));
        assert!(shim.contains("securityLevel: 'loose'"));
        assert!(shim.contains(".render(id, source)"));
        assert!(shim.contains("output.svg"));
        assert!(shim.contains("'rendered'"));
    }

    #[test]
    fn shim_marks_blocks_for_prism_skip_before_loading_mermaid() {
        let shim = mermaid_shim_js();
        let mark_pos = shim
            .find("'mermaid-block', 'no-line-numbers'")
            .expect("shim should mark mermaid pre blocks");
        let script_pos = shim
            .find("document.createElement('script')")
            .expect("shim should load mermaid asset");
        assert!(mark_pos < script_pos);
    }
}
