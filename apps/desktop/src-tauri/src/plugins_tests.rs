use super::*;

fn sample_plugin_dir(id: &str, toml_body: &str) -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("index.html"), "<!doctype html><script type='module' src='./main.js'></script>").unwrap();
    std::fs::write(dir.join("main.js"), "console.log('ok');").unwrap();
    std::fs::write(dir.join("plugin.toml"), toml_body).unwrap();
    (root, dir)
}

#[test]
fn manifest_validation_accepts_valid_manifest_and_rejects_bad_shapes() {
    let (_root, dir) = sample_plugin_dir(
        "speaker-names",
        r#"
schema_version = 1
id = "speaker-names"
name = "Speaker Names"
version = "0.1.0"
description = "Rename speakers after a call."
author = "Test Author"
permissions = ["calls:read", "calls:write", "audio:read", "secrets", "network:api.linear.app"]
hooks = ["on_transcript_ready"]

[[views]]
id = "tab"
slot = "session.tab"
title = "Speakers"

[[actions]]
id = "rename"
title = "Rename speakers"

[[settings]]
key = "api_token"
type = "secret"
label = "Token"
"#,
    );

    let manifest = read_manifest_in(&dir, "speaker-names").unwrap();
    assert_eq!(manifest.id, "speaker-names");
    assert_eq!(manifest.views.len(), 1);
    assert_eq!(manifest.actions.len(), 1);

    // Mismatched folder name must fail.
    assert!(validate_manifest(&manifest, "wrong-folder", &dir).is_err());

    // Reserved plugin ID must fail.
    let mut reserved = manifest.clone();
    reserved.id = "sdk".to_string();
    assert!(validate_manifest(&reserved, "sdk", &dir).is_err());

    // Path traversal in entry must fail.
    let mut traversal = manifest.clone();
    traversal.entry = "../escape.html".to_string();
    assert!(validate_manifest(&traversal, "speaker-names", &dir).is_err());

    // Hook without calls:read must fail.
    let mut missing_perm = manifest.clone();
    missing_perm.permissions = vec!["network".to_string()];
    assert!(validate_manifest(&missing_perm, "speaker-names", &dir).is_err());

    // Secret setting without 'secrets' permission must fail.
    let mut missing_secret_perm = manifest;
    missing_secret_perm.permissions = vec!["calls:read".to_string()];
    assert!(validate_manifest(&missing_secret_perm, "speaker-names", &dir).is_err());
}

#[test]
fn parse_plugin_uri_supports_localhost_and_authority_forms() {
    let sdk1: http::Uri = "simstim-plugin://localhost/sdk/v1.js".parse().unwrap();
    assert_eq!(parse_plugin_uri(&sdk1), Some(PluginUriTarget::Sdk("v1.js".to_string())));

    let sdk2: http::Uri = "simstim-plugin://sdk/theme.css".parse().unwrap();
    assert_eq!(parse_plugin_uri(&sdk2), Some(PluginUriTarget::Sdk("theme.css".to_string())));

    let aud1: http::Uri = "simstim-plugin://localhost/audio/deadbeef01".parse().unwrap();
    assert_eq!(parse_plugin_uri(&aud1), Some(PluginUriTarget::Audio("deadbeef01".to_string())));

    let asset1: http::Uri = "simstim-plugin://localhost/p/my-plugin/index.html?slot=session.tab"
        .parse()
        .unwrap();
    assert_eq!(
        parse_plugin_uri(&asset1),
        Some(PluginUriTarget::PluginAsset {
            plugin_id: "my-plugin".to_string(),
            rel_path: "index.html".to_string(),
        })
    );

    let asset2: http::Uri = "simstim-plugin://my-plugin/sub/helper.js".parse().unwrap();
    assert_eq!(
        parse_plugin_uri(&asset2),
        Some(PluginUriTarget::PluginAsset {
            plugin_id: "my-plugin".to_string(),
            rel_path: "sub/helper.js".to_string(),
        })
    );
}

#[test]
fn serve_plugin_asset_enforces_enablement_confinement_and_cors_headers() {
    let (root, dir) = sample_plugin_dir(
        "demo-plugin",
        r#"
schema_version = 1
id = "demo-plugin"
name = "Demo"
version = "0.1.0"
description = "Demo"
author = "Tester"
"#,
    );
    std::fs::write(dir.join(".secret"), "nope").unwrap();

    let mut cfg = Config::default();
    // Disabled plugin is 403.
    let resp = serve_plugin_asset_from_dir(root.path(), &cfg, "demo-plugin", "index.html");
    assert_eq!(resp.status(), http::StatusCode::FORBIDDEN);

    cfg.enabled_plugins.push("demo-plugin".to_string());
    let ok_resp = serve_plugin_asset_from_dir(root.path(), &cfg, "demo-plugin", "main.js");
    assert_eq!(ok_resp.status(), http::StatusCode::OK);
    assert_eq!(
        ok_resp.headers().get(http::header::ACCESS_CONTROL_ALLOW_ORIGIN).unwrap(),
        "*"
    );
    assert!(ok_resp.headers().contains_key("Content-Security-Policy"));

    // Traversal and dotfiles are rejected with 403.
    assert_eq!(
        serve_plugin_asset_from_dir(root.path(), &cfg, "demo-plugin", "../outside.txt").status(),
        http::StatusCode::FORBIDDEN
    );
    assert_eq!(
        serve_plugin_asset_from_dir(root.path(), &cfg, "demo-plugin", ".secret").status(),
        http::StatusCode::FORBIDDEN
    );
}

#[test]
fn network_permission_matches_wildcard_exact_host_port_and_subdomains() {
    let linear = reqwest::Url::parse("https://api.linear.app/graphql").unwrap();
    let local = reqwest::Url::parse("http://localhost:11434/v1/models").unwrap();
    let evil = reqwest::Url::parse("https://evil.example.com/steal").unwrap();
    let file_url = reqwest::Url::parse("file:///etc/passwd").unwrap();

    assert!(network_permission_allows_url(&["network".to_string()], &linear));
    assert!(network_permission_allows_url(&["network".to_string()], &local));
    assert!(!network_permission_allows_url(&["network".to_string()], &file_url));

    let scoped = vec![
        "network:*.linear.app".to_string(),
        "network:localhost:11434".to_string(),
    ];
    assert!(network_permission_allows_url(&scoped, &linear));
    assert!(network_permission_allows_url(&scoped, &local));
    assert!(!network_permission_allows_url(&scoped, &evil));
    assert!(!network_permission_allows_url(
        &scoped,
        &reqwest::Url::parse("http://localhost:9999/").unwrap()
    ));
}

#[test]
fn apply_plugin_call_patch_edits_transcript_frontmatter_and_enforces_cas_and_live_locks() {
    let notes_dir = tempfile::tempdir().unwrap();
    let call_path = notes_dir.path().join("2026-09-09 10-00-00 call.md");
    let mut t = Transcript::new(Local::now());
    t.set_raw_date("2026-09-09T10:00:00+02:00".to_string());
    t.set_title("Sync".to_string());
    t.set_notes("User notes".to_string());
    t.set_raw_transcript("[00:00:05] Them: Hello world".to_string());
    t.save(&call_path).unwrap();

    // Reject transcript rewrite while recording is active on this path.
    let pending = Arc::new(Mutex::new(crate::session::PendingEdits::default()));
    let err = apply_plugin_call_patch_in(
        notes_dir.path(),
        &call_path,
        "speaker-names",
        PluginCallPatch {
            transcript: Some("[00:00:05] Alex: Hello world".to_string()),
            ..Default::default()
        },
        CallWriters {
            active_path: Some(call_path.as_path()),
            active_pending: Some(pending.clone()),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert!(err.contains("ERR_RECORDING_ACTIVE"), "{err}");

    // Live frontmatter & notes updates route into PendingEdits without touching disk directly.
    let (_, live_fields) = apply_plugin_call_patch_in(
        notes_dir.path(),
        &call_path,
        "speaker-names",
        PluginCallPatch {
            frontmatter: Some(BTreeMap::from([(
                "live_tag".to_string(),
                Some("active".to_string()),
            )])),
            ..Default::default()
        },
        CallWriters {
            active_path: Some(call_path.as_path()),
            active_pending: Some(pending),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(live_fields, vec!["frontmatter"]);

    // Finished session: edit transcript, inject heading (must demote), and set frontmatter.
    apply_plugin_call_patch_in(
        notes_dir.path(),
        &call_path,
        "speaker-names",
        PluginCallPatch {
            transcript: Some("[00:00:05] Alex: Hello world\n## Notes\ninjected".to_string()),
            frontmatter: Some(BTreeMap::from([(
                "speakers_resolved".to_string(),
                Some("true".to_string()),
            )])),
            expected_transcript: Some("[00:00:05] Them: Hello world".to_string()),
            ..Default::default()
        },
        CallWriters::default(),
    )
    .unwrap();

    let updated = parse_session(&call_path).unwrap();
    assert_eq!(updated.notes, "User notes");
    assert!(updated.transcript.starts_with("[00:00:05] Alex: Hello world"));
    assert!(updated.transcript.contains("### Notes"));
    assert_eq!(
        updated.extra_frontmatter,
        vec![("speakers_resolved".to_string(), "true".to_string())]
    );

    // Stale expected_transcript fails with ERR_CONFLICT and leaves file intact.
    let conflict = apply_plugin_call_patch_in(
        notes_dir.path(),
        &call_path,
        "speaker-names",
        PluginCallPatch {
            transcript: Some("overwrite".to_string()),
            expected_transcript: Some("stale".to_string()),
            ..Default::default()
        },
        CallWriters::default(),
    )
    .unwrap_err();
    assert!(conflict.contains("ERR_CONFLICT"), "{conflict}");
}

#[test]
fn workspace_confinement_protects_calls_open_loops_audio_and_outside_paths() {
    let dir = tempfile::tempdir().unwrap();
    let call_path = dir.path().join("2026-09-09 10-00-00 call.md");
    Transcript::new(Local::now()).save(&call_path).unwrap();

    // Writing an ordinary plugin file and nested subfolder file works.
    workspace_write_in(dir.path(), "Glossary.md", "# Glossary\n- Simstim\n", None).unwrap();
    workspace_write_in(dir.path(), "crm/deals.json", "{\"deals\":[]}", None).unwrap();
    assert!(dir.path().join("Glossary.md").is_file());
    assert!(dir.path().join("crm/deals.json").is_file());

    // Traversal, dotfiles, Open loops, audio, and call-shaped root files are rejected.
    assert!(workspace_write_in(dir.path(), "../escape.md", "bad", None).is_err());
    assert!(workspace_write_in(dir.path(), ".hidden.md", "bad", None).is_err());
    assert!(workspace_write_in(dir.path(), "Open loops.md", "bad", None).is_err());
    assert!(workspace_write_in(dir.path(), "fake.m4a", "bad", None).is_err());
    assert!(
        workspace_write_in(
            dir.path(),
            "2026-09-09 10-00-00 call.md",
            "overwrite call",
            None
        )
        .is_err()
    );
    assert!(
        workspace_write_in(
            dir.path(),
            "spoof.md",
            "---\ndate: 2026-09-09T10:00:00+02:00\n---\n\n## Transcript\n\n[00:00:01] Me: hi\n",
            None
        )
        .is_err()
    );

    // Cannot delete a call session via workspace.deleteFile.
    assert!(workspace_delete_in(dir.path(), "2026-09-09 10-00-00 call.md").is_err());
}

#[test]
fn catalog_installer_verifies_sha256_and_aborts_on_tampering() {
    let base = tempfile::tempdir().unwrap();
    let toml_bytes = br#"schema_version = 1
id = "glossary"
name = "Glossary"
version = "0.2.0"
description = "Replace terms."
author = "Tester"
"#
    .to_vec();
    let html_bytes = b"<!doctype html><p>Glossary</p>".to_vec();

    let entry = CatalogPluginEntry {
        id: "glossary".to_string(),
        name: "Glossary".to_string(),
        version: "0.2.0".to_string(),
        description: "Replace terms.".to_string(),
        author: "Tester".to_string(),
        homepage: None,
        min_simstim_version: None,
        permissions: Vec::new(),
        hooks: Vec::new(),
        views: Vec::new(),
        actions: Vec::new(),
        readme: None,
        commit: None,
        files: vec![
            CatalogFileEntry {
                path: "plugin.toml".to_string(),
                sha256: sha256_hex(&toml_bytes),
                bytes: toml_bytes.len() as u64,
            },
            CatalogFileEntry {
                path: "index.html".to_string(),
                sha256: sha256_hex(&html_bytes),
                bytes: html_bytes.len() as u64,
            },
        ],
        installed_version: None,
        compatible: true,
    };

    // Tampered HTML must fail and leave no directory behind.
    let mut bad_files = HashMap::new();
    bad_files.insert("plugin.toml".to_string(), toml_bytes.clone());
    bad_files.insert("index.html".to_string(), b"<!doctype html><p>Tampered!</p>".to_vec());
    assert!(verify_and_stage_catalog_files(base.path(), &entry, &bad_files).is_err());
    assert!(!base.path().join("glossary").exists());

    // Matching hashes succeed atomically.
    let mut good_files = HashMap::new();
    good_files.insert("plugin.toml".to_string(), toml_bytes);
    good_files.insert("index.html".to_string(), html_bytes);
    let installed_dir = verify_and_stage_catalog_files(base.path(), &entry, &good_files).unwrap();
    assert!(installed_dir.join("plugin.toml").is_file());
    assert!(installed_dir.join(".simstim-source.json").is_file());
}

#[test]
fn catalog_install_refuses_permissions_the_user_was_not_shown() {
    let base = tempfile::tempdir().unwrap();
    let toml = br#"schema_version = 1
id = "glossary"
name = "Glossary"
version = "0.2.0"
description = "Replace terms."
author = "Tester"
permissions = ["calls:read", "network"]
"#
    .to_vec();
    let html = b"<!doctype html>".to_vec();
    let file = |path: &str, bytes: &[u8]| CatalogFileEntry {
        path: path.to_string(),
        sha256: sha256_hex(bytes),
        bytes: bytes.len() as u64,
    };
    let entry: CatalogPluginEntry = serde_json::from_value(serde_json::json!({
        "id": "glossary", "name": "Glossary", "version": "0.2.0",
        "description": "Replace terms.", "author": "Tester",
        "permissions": ["calls:read"],
        "files": [file("plugin.toml", &toml), file("index.html", &html)],
    }))
    .unwrap();
    let files = HashMap::from([
        ("plugin.toml".to_string(), toml),
        ("index.html".to_string(), html),
    ]);
    let err = verify_and_stage_catalog_files(base.path(), &entry, &files).unwrap_err();
    assert!(err.contains("permissions"), "{err}");
    assert!(!base.path().join("glossary").exists());
}

#[test]
fn csp_lets_images_reach_only_permitted_hosts() {
    let perms = |list: &[&str]| list.iter().map(|p| p.to_string()).collect::<Vec<_>>();
    let img = |list: &[&str]| {
        plugin_csp(&perms(list))
            .split(';')
            .find(|d| d.trim().starts_with("img-src"))
            .unwrap()
            .to_string()
    };
    assert!(!img(&["calls:read"]).contains("https:"));
    assert!(img(&["network"]).ends_with(" https: http:"));
    let scoped = img(&["calls:read", "network:api.linear.app"]);
    assert!(scoped.ends_with(" https://api.linear.app http://api.linear.app"), "{scoped}");

    for bad in ["network:a;script-src", "network:a, b", "network:'self'", "network:", "network:*.", "network:a*b"] {
        assert!(validate_permission_token(bad).is_err(), "{bad}");
    }
    for good in ["network:*", "network:*.linear.app", "network:localhost:11434", "network:[::1]:80"] {
        assert!(validate_permission_token(good).is_ok(), "{good}");
    }
}

#[test]
fn a_damaged_storage_file_is_reported_instead_of_being_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("storage.json");
    assert!(read_json_map(&path).unwrap().is_empty());
    std::fs::write(&path, "{\"rules\": [").unwrap();
    assert!(read_json_map(&path).unwrap_err().contains("damaged"));
}

#[test]
fn redirects_follow_fetch_semantics_and_name_the_credential_headers() {
    use reqwest::{Method, StatusCode};
    assert!(redirect_becomes_get(StatusCode::SEE_OTHER, &Method::PUT));
    assert!(redirect_becomes_get(StatusCode::FOUND, &Method::POST));
    assert!(!redirect_becomes_get(StatusCode::FOUND, &Method::PUT));
    assert!(!redirect_becomes_get(StatusCode::TEMPORARY_REDIRECT, &Method::POST));
    assert!(is_credential_header("Authorization") && is_credential_header("cookie"));
    assert!(!is_credential_header("content-type"));
}

#[test]
fn long_operations_are_counted_until_each_one_ends() {
    let state = PluginState::default();
    {
        let _a = state.begin_long_op();
        let _b = state.begin_long_op();
        assert_eq!(*state.active_long_ops.lock(), 2);
    }
    assert_eq!(*state.active_long_ops.lock(), 0);
}
