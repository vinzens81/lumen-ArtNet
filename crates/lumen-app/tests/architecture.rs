//! The hexagonal rules, checked on the `[dependencies]` of every crate: the domain depends on nothing of Lumen and no
//! framework, the application only on the domain, adapters on domain and application but not on each other, and
//! only the app and the desktop app wire adapters together.

use std::collections::BTreeMap;
use std::path::Path;

/// Frameworks and infrastructure that stay out of domain and application.
const INFRASTRUCTURE: &[&str] = &["axum", "tokio", "tower", "tower-http", "rusqlite", "serde_yaml_ng", "socket2", "if-addrs", "tauri"];

fn dependencies() -> BTreeMap<String, Vec<String>> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut result = BTreeMap::new();
    for entry in std::fs::read_dir(crates).unwrap() {
        let manifest = entry.unwrap().path().join("Cargo.toml");
        let Ok(text) = std::fs::read_to_string(&manifest) else { continue };
        let name = text
            .lines()
            .find_map(|l| l.strip_prefix("name = \""))
            .map(|n| n.trim_end_matches('"').to_string())
            .unwrap();
        let mut deps = vec![];
        let mut section = String::new();
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                section = line.to_string();
            } else if section == "[dependencies]"
                && let Some((dep, _)) = line.split_once('=')
            {
                deps.push(dep.trim().to_string());
            }
        }
        result.insert(name, deps);
    }
    result
}

fn lumen(deps: &[String]) -> Vec<&str> {
    deps.iter().map(String::as_str).filter(|d| d.starts_with("lumen-")).collect()
}

#[test]
fn domain_depends_on_nothing_of_lumen_and_no_framework() {
    let all = dependencies();
    let domain = &all["lumen-domain"];
    assert!(lumen(domain).is_empty(), "{domain:?}");
    assert!(domain.iter().all(|d| !INFRASTRUCTURE.contains(&d.as_str())), "{domain:?}");
}

#[test]
fn application_depends_only_on_the_domain() {
    let all = dependencies();
    let application = &all["lumen-application"];
    assert_eq!(lumen(application), ["lumen-domain"]);
    assert!(application.iter().all(|d| !INFRASTRUCTURE.contains(&d.as_str())), "{application:?}");
}

#[test]
fn adapters_do_not_depend_on_each_other() {
    let all = dependencies();
    let adapters: Vec<_> = all.keys().filter(|n| n.starts_with("lumen-adapter-")).collect();
    assert!(adapters.len() >= 5, "{adapters:?}");
    for adapter in adapters {
        for dep in lumen(&all[adapter]) {
            assert!(matches!(dep, "lumen-domain" | "lumen-application"), "{adapter} depends on {dep}");
        }
    }
}

#[test]
fn only_the_apps_wire_adapters() {
    for (name, deps) in dependencies() {
        if !matches!(name.as_str(), "lumen-app" | "lumen-desktop") {
            for dep in lumen(&deps) {
                assert!(!matches!(dep, "lumen-app" | "lumen-desktop"), "{name} depends on {dep}");
                assert!(!dep.starts_with("lumen-adapter-") || name.starts_with("lumen-app"), "{name} depends on {dep}");
            }
        }
    }
}
