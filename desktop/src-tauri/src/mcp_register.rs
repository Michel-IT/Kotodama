//! Registers this app's `--mcp` server in the agent clients installed on the computer (Claude Code, Codex), and
//! reports where it stands, for the Integrations tab.
//!
//! Nothing is hardcoded: the server name comes from the product name (`mcp_tools::server_name`), the command
//! from the running executable (the AppImage file on Linux, not its temporary mount), and the clients are found
//! on the PATH at runtime. Registration goes through each client's own CLI, so its config format stays its
//! business: Claude Code `claude mcp add --scope user <name> -- "<exe>" --mcp`, Codex
//! `codex mcp add <name> -- "<exe>" --mcp`. An entry with the same name that points elsewhere (an older install,
//! a moved app) is replaced; one that already matches is left alone, so registering twice never duplicates.

use serde::Serialize;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The argument that turns the executable into the MCP server (see `main.rs`).
const MCP_ARG: &str = "--mcp";
/// Longest a client CLI may take. `claude mcp get` health-checks the server, which starts it once.
const CLI_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, PartialEq)]
enum Client {
    Claude,
    Codex,
}

impl Client {
    const ALL: [Client; 2] = [Client::Claude, Client::Codex];
    fn id(self) -> &'static str {
        match self {
            Client::Claude => "claude",
            Client::Codex => "codex",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Client::Claude => "Claude Code",
            Client::Codex => "Codex",
        }
    }
    fn from_id(id: &str) -> Option<Client> {
        Client::ALL.into_iter().find(|c| c.id() == id)
    }
}

#[derive(Serialize, Clone)]
pub struct ClientStatus {
    id: &'static str,
    label: &'static str,
    /// `missing` (client not installed), `absent` (installed, server not registered), `ok` (registered with this
    /// executable), `other` (registered, but pointing to another executable), `error` (the client failed).
    state: &'static str,
    /// The command currently registered, when there is one.
    registered: Option<String>,
    /// Client output on error, for the tooltip.
    detail: String,
}

#[derive(Serialize)]
pub struct McpStatus {
    name: String,
    exe: String,
    /// Development build: never registered (its path is a build folder that changes and disappears).
    dev: bool,
    clients: Vec<ClientStatus>,
}

/// The executable the clients must start: the AppImage itself on Linux (the running binary sits in a
/// temporary mount that changes at every launch), otherwise the running executable.
fn exe_path() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    if let Some(p) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    std::env::current_exe().ok().map(|p| std::fs::canonicalize(&p).map(strip_verbatim).unwrap_or(p))
}

/// `canonicalize` on Windows returns `\\?\C:\...`, which the clients would store as such.
fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => p,
    }
}

/// PATH as an app started from the desktop sees it, plus the folders where the clients' installers put their
/// command when the desktop session does not know them (on macOS an app gets a minimal PATH, without Homebrew
/// or npm). Also handed to the child, so an npm shim finds `node`.
fn search_path() -> OsString {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    if let Some(h) = &home {
        dirs.push(h.join(".local").join("bin"));
    }
    #[cfg(windows)]
    if let Some(a) = std::env::var_os("APPDATA") {
        dirs.push(PathBuf::from(a).join("npm"));
    }
    #[cfg(not(windows))]
    {
        // The login shell knows the user's real PATH (nvm, Homebrew, npm prefix...).
        if let Some(p) = login_shell_path() {
            dirs.extend(std::env::split_paths(&p));
        }
        if let Some(h) = &home {
            dirs.push(h.join(".claude").join("local"));
            dirs.push(h.join(".npm-global").join("bin"));
        }
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|d| seen.insert(d.clone()));
    std::env::join_paths(dirs).unwrap_or_default()
}

#[cfg(not(windows))]
fn login_shell_path() -> Option<OsString> {
    let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into());
    let out = run_with_timeout(Command::new(shell).args(["-lc", "printf %s \"$PATH\""]), Duration::from_secs(5)).ok()?;
    (out.0 && !out.1.trim().is_empty()).then(|| OsString::from(out.1.trim()))
}

/// The client's command on the PATH (on Windows also `.cmd`/`.bat`/`.ps1`-less npm shims via PATHEXT).
fn find_cli(name: &str, path: &OsString) -> Option<PathBuf> {
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".into()).split(';').filter(|e| !e.is_empty()).map(|e| e.to_lowercase()).collect()
    } else {
        vec![String::new()]
    };
    for dir in std::env::split_paths(path) {
        for ext in &exts {
            let cand = dir.join(format!("{name}{ext}"));
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// Runs a client CLI hidden, draining both pipes on their own threads, killed (by its own PID) past `limit`.
/// Returns (success, stdout, stderr).
fn run_with_timeout(cmd: &mut Command, limit: Duration) -> Result<(bool, String, String), String> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let drain = |r: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut s = String::new();
            if let Some(mut r) = r {
                let mut b = Vec::new();
                let _ = r.read_to_end(&mut b);
                s = String::from_utf8_lossy(&b).into_owned();
            }
            s
        })
    };
    let out_t = drain(child.stdout.take().map(|r| Box::new(r) as Box<dyn Read + Send>));
    let err_t = drain(child.stderr.take().map(|r| Box::new(r) as Box<dyn Read + Send>));
    let started = Instant::now();
    let status = loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            break st;
        }
        if started.elapsed() > limit {
            kill_tree(&mut child);
            return Err("timeout".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    Ok((status.success(), out_t.join().unwrap_or_default(), err_t.join().unwrap_or_default()))
}

/// Ends the child and everything it started: on Windows an npm shim (`claude.cmd`, `codex.cmd`) is a `cmd.exe`
/// whose `node` child would outlive a plain kill. By PID, never by name.
fn kill_tree(child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000)
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Ends this app's own `--mcp` servers (started by Claude Code or Codex), the running app excepted. On Windows an
/// executable in use cannot be replaced, so an update would fail while an agent session keeps one open; the
/// client sees its server end and starts it again in its next session. Elsewhere there is nothing to do: the file
/// can be replaced while it runs.
pub fn stop_mcp_servers() {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let Some(name) = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())) else {
            return;
        };
        if name.contains('\'') {
            return;
        }
        let script = format!(
            "Get-CimInstance Win32_Process -Filter \"Name='{name}'\" | Where-Object {{ $_.ProcessId -ne {pid} -and $_.CommandLine -match '\\s--mcp(\\s|$)' }} | ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }}",
            pid = std::process::id()
        );
        let _ = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000)
            .status();
    }
}

fn cli(client: Client, path: &OsString) -> Option<PathBuf> {
    find_cli(client.id(), path)
}

fn invoke(bin: &Path, path: &OsString, args: &[&str]) -> Result<(bool, String, String), String> {
    let mut c = Command::new(bin);
    c.args(args).env("PATH", path);
    run_with_timeout(&mut c, CLI_TIMEOUT)
}

/// The command (`<exe> <args>`) the client has registered under `name`, if any.
fn registered(client: Client, bin: &Path, path: &OsString, name: &str) -> Result<Option<String>, String> {
    match client {
        Client::Claude => {
            let (ok, out, err) = invoke(bin, path, &["mcp", "get", name])?;
            if !ok {
                // "No MCP server found with name ..." is the normal "not registered" answer.
                let all = format!("{out}{err}").to_lowercase();
                return if all.contains("no mcp server") || all.contains("not found") { Ok(None) } else { Err(format!("cli:{}", err.trim())) };
            }
            let field = |k: &str| out.lines().find_map(|l| l.trim().strip_prefix(k).map(|v| v.trim().to_string()));
            let command = field("Command:").unwrap_or_default();
            let args = field("Args:").unwrap_or_default();
            Ok(Some(format!("{command} {args}").trim().to_string()))
        }
        Client::Codex => {
            let (ok, out, err) = invoke(bin, path, &["mcp", "get", name, "--json"])?;
            if !ok {
                let all = format!("{out}{err}").to_lowercase();
                return if all.contains("no mcp server") || all.contains("not found") { Ok(None) } else { Err(format!("cli:{}", err.trim())) };
            }
            let v: serde_json::Value = serde_json::from_str(out.trim()).map_err(|e| e.to_string())?;
            let t = &v["transport"];
            let command = t["command"].as_str().unwrap_or("").to_string();
            let args: Vec<&str> = t["args"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
            Ok(Some(format!("{command} {}", args.join(" ")).trim().to_string()))
        }
    }
}

/// True when the registered command is this executable with `--mcp` (paths compared case-insensitively on
/// Windows, with or without quotes).
fn matches(registered: &str, exe: &Path) -> bool {
    let norm = |s: &str| {
        let s = s.replace('"', "");
        if cfg!(windows) { s.replace('/', "\\").to_lowercase() } else { s }
    };
    norm(registered) == norm(&format!("{} {MCP_ARG}", exe.display()))
}

fn status_of(client: Client, path: &OsString, name: &str, exe: Option<&Path>) -> ClientStatus {
    let mk = |state, registered, detail: String| ClientStatus { id: client.id(), label: client.label(), state, registered, detail };
    let Some(bin) = cli(client, path) else { return mk("missing", None, String::new()) };
    match registered(client, &bin, path, name) {
        Err(e) => mk("error", None, e),
        Ok(None) => mk("absent", None, String::new()),
        Ok(Some(cmd)) => {
            let same = exe.is_some_and(|e| matches(&cmd, e));
            // Every status check repairs Codex's wait for this server: registrations made before it existed get it too.
            if same && client == Client::Codex {
                codex_tool_timeout(name);
            }
            mk(if same { "ok" } else { "other" }, Some(cmd), String::new())
        }
    }
}

fn status_all() -> McpStatus {
    let path = search_path();
    let name = crate::mcp_tools::server_name();
    let exe = exe_path();
    let clients = Client::ALL.iter().map(|c| status_of(*c, &path, &name, exe.as_deref())).collect();
    McpStatus { name, exe: exe.map(|p| p.display().to_string()).unwrap_or_default(), dev: cfg!(debug_assertions), clients }
}

fn remove(client: Client, bin: &Path, path: &OsString, name: &str) -> Result<(), String> {
    let args: Vec<&str> = match client {
        Client::Claude => vec!["mcp", "remove", name, "--scope", "user"],
        Client::Codex => vec!["mcp", "remove", name],
    };
    let (ok, _out, err) = invoke(bin, path, &args)?;
    if ok { Ok(()) } else { Err(format!("cli:{}", err.trim())) }
}

fn register(client: Client) -> Result<ClientStatus, String> {
    if cfg!(debug_assertions) {
        return Err("dev".into());
    }
    let path = search_path();
    let name = crate::mcp_tools::server_name();
    let exe = exe_path().ok_or("noexe")?;
    let bin = cli(client, &path).ok_or("missing")?;
    match registered(client, &bin, &path, &name)? {
        Some(cmd) if matches(&cmd, &exe) => return Ok(status_of(client, &path, &name, Some(&exe))),
        Some(_) => remove(client, &bin, &path, &name)?,
        None => {}
    }
    let exe_s = exe.display().to_string();
    let args: Vec<&str> = match client {
        Client::Claude => vec!["mcp", "add", "--scope", "user", &name, "--", &exe_s, MCP_ARG],
        Client::Codex => vec!["mcp", "add", &name, "--", &exe_s, MCP_ARG],
    };
    let (ok, out, err) = invoke(&bin, &path, &args)?;
    if !ok {
        return Err(format!("cli:{}{}", err.trim(), out.trim()));
    }
    Ok(status_of(client, &path, &name, Some(&exe)))
}

/// Seconds Codex waits for one tool call of this server. Its default (60 s) is shorter than a send through the
/// agent channel: the longest call the channel allows, plus a minute for connecting and starting the app.
const CODEX_TOOL_TIMEOUT_SECS: u64 = crate::agent_channel::MAX_CALL_SECS + 60;

/// `codex mcp add` has no option for the tool timeout: the line goes into the server's own table of Codex's
/// `config.toml`, once, and only there (nothing else in the file is touched).
fn codex_tool_timeout(name: &str) {
    let home = std::env::var_os("CODEX_HOME").map(PathBuf::from).or_else(|| {
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(|h| PathBuf::from(h).join(".codex"))
    });
    let Some(file) = home.map(|h| h.join("config.toml")) else { return };
    let Ok(text) = std::fs::read_to_string(&file) else { return };
    if let Some(new) = with_tool_timeout(&text, name, CODEX_TOOL_TIMEOUT_SECS) {
        // Written beside it, then renamed over it: Codex never reads a half-written file.
        let tmp = file.with_extension("toml.kotodama");
        if std::fs::write(&tmp, new).is_ok() && std::fs::rename(&tmp, &file).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

/// The TOML text with `tool_timeout_sec` set in `[mcp_servers.<name>]`, or `None` when there is nothing to change
/// (no such table, or the key is already there: a value the user chose stays).
fn with_tool_timeout(text: &str, name: &str, secs: u64) -> Option<String> {
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let header = format!("[mcp_servers.{name}]");
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.iter().position(|l| l.trim() == header)?;
    let end = lines[start + 1..].iter().position(|l| l.trim_start().starts_with('[')).map_or(lines.len(), |i| start + 1 + i);
    if lines[start + 1..end].iter().any(|l| l.trim_start().starts_with("tool_timeout_sec")) {
        return None;
    }
    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    out.insert(start + 1, format!("tool_timeout_sec = {secs}"));
    let mut joined = out.join(nl);
    if text.ends_with('\n') {
        joined.push_str(nl);
    }
    Some(joined)
}

fn unregister(client: Client) -> Result<ClientStatus, String> {
    let path = search_path();
    let name = crate::mcp_tools::server_name();
    let bin = cli(client, &path).ok_or("missing")?;
    if registered(client, &bin, &path, &name)?.is_some() {
        remove(client, &bin, &path, &name)?;
    }
    Ok(status_of(client, &path, &name, exe_path().as_deref()))
}

/// Where the server stands in every supported client.
#[tauri::command]
pub async fn mcp_status() -> Result<McpStatus, String> {
    tauri::async_runtime::spawn_blocking(status_all).await.map_err(|e| e.to_string())
}

/// Registers the server in one client (`claude` | `codex`); returns that client's new status. Errors are codes the
/// interface translates: `dev`, `missing`, `noexe`, `timeout`, or `cli:<the client's own message>`.
#[tauri::command]
pub async fn mcp_register(client: String) -> Result<ClientStatus, String> {
    let c = Client::from_id(&client).ok_or("unknown client")?;
    tauri::async_runtime::spawn_blocking(move || register(c)).await.map_err(|e| e.to_string())?
}

/// Removes the server from one client.
#[tauri::command]
pub async fn mcp_unregister(client: String) -> Result<ClientStatus, String> {
    let c = Client::from_id(&client).ok_or("unknown client")?;
    tauri::async_runtime::spawn_blocking(move || unregister(c)).await.map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_registration_matches_with_or_without_quotes() {
        let exe = if cfg!(windows) { PathBuf::from(r"C:\Apps\My App\app.exe") } else { PathBuf::from("/Apps/My App/app") };
        let plain = format!("{} --mcp", exe.display());
        let quoted = format!("\"{}\" --mcp", exe.display());
        assert!(matches(&plain, &exe));
        assert!(matches(&quoted, &exe));
        assert!(!matches(&format!("{} --other", exe.display()), &exe));
    }

    #[test]
    fn codex_timeout_goes_into_the_server_table_once() {
        let t = "a = 1\n\n[mcp_servers.app]\ncommand = 'x'\nargs = [\"--mcp\"]\n\n[windows]\nsandbox = 1\n";
        let out = with_tool_timeout(t, "app", 900).unwrap();
        assert!(out.contains("[mcp_servers.app]\ntool_timeout_sec = 900\ncommand"));
        assert!(out.ends_with("sandbox = 1\n"));
        assert!(with_tool_timeout(&out, "app", 900).is_none());
        assert!(with_tool_timeout(t, "other", 900).is_none());
    }

    #[test]
    fn verbatim_prefix_is_removed() {
        assert_eq!(strip_verbatim(PathBuf::from(r"\\?\C:\x\y.exe")), PathBuf::from(r"C:\x\y.exe"));
    }
}
