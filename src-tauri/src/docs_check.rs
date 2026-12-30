// OmniDeck — checks that the docs keep up with the code (test builds only).

/// Every key a default config has is in the README's Configuration section, so a new key
/// cannot ship undocumented (PK-7). Keys the program writes for itself are left out, and
/// `[[apps]]` is a list whose fields are documented with its example.
#[test]
fn readme_documents_every_config_key() {
    use crate::config::{Config, LaunchOverride};
    const README: &str = include_str!("../../README.md");
    const OWN: &[&str] = &["config_version", "apps", "favorites", "recent_apps", "onboarded", "pin_hash", "locked_categories"];
    let mut cfg = Config::default();
    cfg.launch_overrides.insert("x".into(), LaunchOverride::default());
    let v = toml::Value::try_from(&cfg).unwrap();
    let mut missing = Vec::new();
    fn walk(t: &toml::value::Table, path: &str, own: &[&str], readme: &str, missing: &mut Vec<String>) {
        for (k, v) in t {
            if own.contains(&k.as_str()) {
                continue;
            }
            let key = if path == "launch_overrides" { "launch_overrides".to_string() } else { k.clone() };
            let named = [format!("{key} ="), format!("[{key}"), format!("`{key}`")];
            if path != "launch_overrides" && !named.iter().any(|n| readme.contains(n.as_str())) {
                missing.push(format!("{path}.{k}"));
            }
            if let toml::Value::Table(sub) = v {
                let next = if path == "launch_overrides" { "launch_overrides.x".to_string() } else { k.clone() };
                walk(sub, &next, own, readme, missing);
            }
        }
    }
    walk(v.as_table().unwrap(), "", OWN, README, &mut missing);
    assert!(missing.is_empty(), "config keys the README does not document: {missing:?}");
}
