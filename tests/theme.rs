//! Guard the shipped review shell's light/dark token contract, not the retired legacy CSS.

use std::collections::BTreeMap;

const SHELL: &str = include_str!("../assets/ui/index.html");

fn declarations(selector: &str) -> BTreeMap<&'static str, &'static str> {
    let (_, rest) = SHELL
        .split_once(selector)
        .expect("shipped palette selector");
    let (body, _) = rest.split_once('}').expect("closed palette rule");
    body.split(';')
        .filter_map(|declaration| declaration.split_once(':'))
        .map(|(name, value)| (name.trim(), value.trim()))
        .collect()
}

#[test]
fn shipped_review_palette_has_light_and_dark_values_for_each_token() {
    let light = declarations(".review-layout,.review-mobile-sheet{");
    let dark = declarations("[data-theme=dark] :is(.review-layout,.review-mobile-sheet){");
    assert!(!light.is_empty());
    assert_eq!(
        light.keys().collect::<Vec<_>>(),
        dark.keys().collect::<Vec<_>>()
    );
    for token in [
        "--review-bg",
        "--review-fg",
        "--review-muted",
        "--review-accent",
    ] {
        assert_ne!(light[token], dark[token], "{token} must change with theme");
        assert!(
            SHELL.contains(&format!("var({token})")),
            "{token} must be used by the shell"
        );
    }
    assert!(SHELL.contains("<script id=\"discuss-theme-bootstrap\">"));
    assert!(SHELL.contains("document.documentElement.dataset.theme = dark ? 'dark' : 'light'"));
}
