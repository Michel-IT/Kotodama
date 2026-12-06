fn main() {
    // Declares EVERY app command so Tauri generates a scoped ACL permission for each
    // (`allow-<command>`). NOTE: declaring even ONE command here switches the whole app from
    // "custom commands unrestricted" to "every custom command needs an explicit grant" -- so once
    // we declare any, we must declare (and grant back) ALL of them, or the undeclared ones start
    // failing with "not allowed... Command not found" (this broke show_provider_tab once already).
    let commands: &[&str] = &[
        "show_provider_tab", "kotodama_broadcast", "kotodama_push", "kotodama_prewarm",
        "provider_login_probe",
        "mark_provider_known", "kotodama_cancel", "get_kotodama_sessions", "save_kotodama_sessions",
        "inline_toast", "inline_finish", "inline_fail", "close_provider_view",
        "set_provider_top_extra", "provider_reload", "provider_back",
        "set_provider_menu_labels",
        "provider_suppress", "provider_dock", "open_download_path", "reveal_download_path",
        "accept_clipboard", "hide_toast", "paste_pending_origin", "copy_pending", "toast_fit", "app_write_clipboard", "show_main", "hide_main",
        "get_settings", "get_system_locale", "open_url", "set_settings", "save_ui_state",
        "set_tray_labels", "get_recipes", "save_recipes", "get_recipe_constraints", "save_recipe_constraints", "set_last_answer",
        "check_for_update", "install_update",
        "quit_app", "restart_app",
        "kotodama_set_attachments", "kotodama_reuse_attachments", "kotodama_file_info", "kotodama_read_aloud", "kotodama_regenerate", "kotodama_media_load", "kotodama_media_export", "admin_start_state", "set_admin_start", "restart_as_admin", "kotodama_media_delete", "provider_icon",
        "kotodama_qwen_decision", "provider_icon_offer",
        "terms_get", "terms_accept", "terms_decline", "terms_withdraw", "terms_set_provider", "terms_set_providers", "terms_consent_json", "terms_export_file",
        "mcp_status", "mcp_register", "mcp_unregister",
        "agent_decide", "agent_limits", "agent_result", "agent_log_open", "agent_pending", "agent_config",
    ];
    app_metadata_env();
    let attrs = tauri_build::Attributes::new()
        .app_manifest(tauri_build::AppManifest::new().commands(commands));
    tauri_build::try_build(attrs).expect("tauri-build failed");
}

/// Exposes the app's own name and identifier from `tauri.conf.json` as compile-time variables
/// (`APP_PRODUCT_NAME`, `APP_IDENTIFIER`), so code that runs without a Tauri context (the `--mcp`
/// server, the early settings load) never hardcodes them.
fn app_metadata_env() {
    println!("cargo:rerun-if-changed=tauri.conf.json");
    let raw = std::fs::read_to_string("tauri.conf.json").expect("tauri.conf.json not readable");
    let conf: serde_json::Value = serde_json::from_str(&raw).expect("tauri.conf.json is not valid JSON");
    let field = |k: &str| conf.get(k).and_then(|v| v.as_str()).unwrap_or_else(|| panic!("tauri.conf.json: `{k}` missing")).to_string();
    println!("cargo:rustc-env=APP_PRODUCT_NAME={}", field("productName"));
    println!("cargo:rustc-env=APP_IDENTIFIER={}", field("identifier"));
}
