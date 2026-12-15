fn main() {
    // rust_i18n::i18n! embeds the locale files at compile time.
    println!("cargo:rerun-if-changed=locales");
    println!("cargo:rerun-if-changed=../../extensions");
    let package = std::path::Path::new("../../extensions/templates");
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(package.join("manifest.json")).expect("Templates manifest"),
    )
    .expect("valid manifest");
    assert_eq!(manifest["id"], "org.soflution.templates");
    assert_eq!(manifest["api"], 1);
    assert_eq!(
        manifest["surfaces"],
        serde_json::json!(["panel", "workspace", "compose"])
    );
    assert_eq!(
        manifest["permissions"],
        serde_json::json!(["templates", "active-draft"])
    );
    assert_eq!(manifest["optional"], serde_json::json!(["assistants"]));
    println!(
        "cargo:rustc-env=TEMPLATES_VERSION={}",
        manifest["version"].as_str().expect("package version")
    );
    let mut files = std::fs::read_dir(package.join("community"))
        .expect("community directory")
        .map(|entry| entry.expect("template entry").path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
        .collect::<Vec<_>>();
    files.sort();
    let mut catalog = Vec::new();
    for path in files {
        let bytes = std::fs::read(path).expect("community template");
        assert!(bytes.len() <= 2 * 1024 * 1024);
        let template: serde_json::Value =
            serde_json::from_slice(&bytes).expect("valid template file");
        assert_eq!(template["format"], 1);
        for key in ["name", "subject", "html"] {
            assert!(template[key].is_string());
        }
        assert!(template.get("id").is_none() && template.get("account").is_none());
        catalog.push(template);
    }
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("build output"));
    std::fs::write(
        out.join("templates.json"),
        serde_json::to_vec(&catalog).expect("template catalog"),
    )
    .expect("write catalog");
}
