// In release builds, hide the console on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // `--mcp`: MCP server on stdio for agents (Claude Code, Codex). Decided before the app starts, so no window,
    // tray or single-instance lock is ever touched. Without a console (release on Windows) the pipes the client
    // hands over are still the process's standard handles, which is all the stdio transport needs.
    if std::env::args().skip(1).any(|a| a == "--mcp") {
        std::process::exit(app_lib::run_mcp());
    }
    app_lib::run();
}
