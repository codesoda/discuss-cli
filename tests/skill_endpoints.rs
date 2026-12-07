//! Keep the public route reference in sync with real bindings without testing English wording.

#[test]
fn every_advertised_endpoint_has_a_public_route_entry() {
    let routes: Vec<_> = include_str!("../README.md")
        .lines()
        .filter_map(|line| line.split('|').nth(2))
        .map(|cell| cell.trim().trim_matches('`'))
        .collect();
    let endpoints = discuss::session_endpoints("http://127.0.0.1:49152");
    for (name, url) in endpoints.as_object().unwrap() {
        let path = url
            .as_str()
            .unwrap()
            .strip_prefix("http://127.0.0.1:49152")
            .expect("endpoint uses the supplied API origin")
            .replace("{threadId}", "{id}");
        assert!(routes.contains(&path.as_str()), "missing {name}: {path}");
    }
}
