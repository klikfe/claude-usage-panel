//! Talks to the user's own Claude Code. It makes the account requests and holds the sign-in;
//! this app only runs it and reads the limits it saves, and never opens its credentials.
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const NO_WINDOW: u32 = 0x0800_0000;
const NEW_CONSOLE: u32 = 0x10;
/// The first version checked to answer `-p /usage` itself. An older one might pass it to the
/// model as a question, which would spend the user's tokens.
const MIN: (u32, u32, u32) = (2, 1, 353);

#[derive(Clone, PartialEq, Debug)]
pub enum Found { Missing, Old, At(PathBuf) }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Auth { Out, NoPlan, In, Unknown }

pub fn hidden(exe: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = Command::new(exe);
    c.creation_flags(NO_WINDOW).stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::null());
    c
}

/// Runs Claude Code out of sight, from our own folder so no project settings or hooks load.
fn run(exe: &Path, args: &[&str]) -> Option<String> {
    let dir = crate::settings::folder();
    let _ = std::fs::create_dir_all(&dir);
    let mut p = hidden(exe).args(args).current_dir(dir).env("CLAUDE_CODE_SAFE_MODE", "1").stdout(Stdio::piped()).spawn().ok()?;
    let out = p.stdout.take()?;
    let read = std::thread::spawn(move || { let mut s = String::new(); let _ = std::io::Read::read_to_string(&mut { out }, &mut s); s });
    let start = Instant::now();
    while p.try_wait().ok()?.is_none() {
        if start.elapsed() > Duration::from_secs(40) { let _ = p.kill(); let _ = p.wait(); return None }
        std::thread::sleep(Duration::from_millis(40));
    }
    read.join().ok()
}

fn version(s: &str) -> Option<(u32, u32, u32)> {
    let mut n = s.split_whitespace().next()?.split(['.', '-']).map(|p| p.parse().ok());
    Some((n.next()??, n.next()??, n.next()??))
}

/// Every copy of Claude Code on this PC and what it belongs to: editors, the desktop app, the terminal.
/// They all share one sign-in and one set of logs, except that the desktop app signs in by itself.
fn places() -> Vec<(&'static str, PathBuf)> {
    let var = |k: &str| PathBuf::from(std::env::var_os(k).unwrap_or_default());
    let list = |p: PathBuf| std::fs::read_dir(p).into_iter().flatten().flatten();
    let home = var("USERPROFILE");
    let mut v = vec![];
    for (name, dir) in [("VS Code", ".vscode"), ("VS Code Insiders", ".vscode-insiders"), ("VSCodium", ".vscode-oss"), ("Cursor", ".cursor"), ("Windsurf", ".windsurf"), ("Antigravity", ".antigravity")] {
        for e in list(home.join(dir).join("extensions")).filter(|e| e.file_name().to_string_lossy().starts_with("anthropic.claude-code-")) {
            v.push((name, e.path().join("resources/native-binary/claude.exe")));
        }
    }
    // The desktop app keeps its copy in its own data folder, which moves when it comes from the Store.
    let store = list(var("LOCALAPPDATA").join("Packages")).filter(|e| e.file_name().to_string_lossy().starts_with("Claude_")).map(|e| e.path().join("LocalCache/Roaming"));
    for d in store.chain([var("APPDATA")]) { v.extend(list(d.join("Claude/claude-code")).map(|e| ("the desktop app", e.path().join("claude.exe")))) }
    v.extend([home.join(".local/bin/claude.exe"), var("APPDATA").join("npm/node_modules/@anthropic-ai/claude-code/bin/claude.exe")].map(|p| ("the terminal", p)));
    // The desktop app itself has the same file name, and running it would open its window.
    v.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).map(|p| ("the terminal", p.join("claude.exe")))
        .filter(|(_, p)| { let s = p.to_string_lossy().to_lowercase(); !s.contains("windowsapps") && !s.contains("anthropicclaude") }));
    v.retain(|p| p.1.is_file());
    v
}
/// "VS Code and the terminal"
pub fn homes() -> String {
    let mut v: Vec<&str> = places().into_iter().map(|p| p.0).collect();
    v.dedup();
    join(&v)
}
fn join(v: &[&str]) -> String {
    match v { [] => String::new(), [a] => a.to_string(), [a @ .., z] => format!("{} and {z}", a.join(", ")) }
}

pub fn find() -> Found {
    static KNOWN: Mutex<Option<PathBuf>> = Mutex::new(None);
    let mut known = KNOWN.lock().unwrap();
    if let Some(p) = known.as_ref().filter(|p| p.is_file()) { return Found::At(p.clone()) }
    let all = places();
    *known = all.iter().map(|p| &p.1).find(|p| run(p, &["--version"]).and_then(|s| version(&s)).is_some_and(|v| v >= MIN)).cloned();
    match &*known { Some(p) => Found::At(p.clone()), None if all.is_empty() => Found::Missing, None => Found::Old }
}

pub fn auth(exe: &Path) -> Auth {
    let Some(v) = run(exe, &["auth", "status"]).and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()) else { return Auth::Unknown };
    match v["loggedIn"].as_bool() {
        Some(true) if v["subscriptionType"].is_string() => Auth::In,
        Some(true) => Auth::NoPlan,
        Some(false) => Auth::Out,
        None => Auth::Unknown,
    }
}

/// Has Claude Code look up the limits, which it saves to its own profile file. Costs no tokens.
/// Returns false if the reply came from the model instead, so it must not be asked again.
pub fn refresh(exe: &Path) -> bool {
    let out = run(exe, &["-p", "/usage", "--output-format", "json", "--no-session-persistence", "--strict-mcp-config"]);
    out.and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).is_none_or(|v| free(&v))
}
fn free(v: &serde_json::Value) -> bool { v["num_turns"].as_u64().unwrap_or(0) == 0 && v["total_cost_usd"].as_f64().unwrap_or(0.0) == 0.0 }

/// Anthropic's own installer.
pub fn install() -> bool {
    hidden("powershell.exe").args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", "$ErrorActionPreference='Stop'; irm https://claude.ai/install.ps1 | iex"]).status().is_ok_and(|s| s.success())
}

/// Claude Code's own sign-in: it opens Anthropic's page in the browser. The window stays visible
/// because it asks for a code there when the browser cannot report back by itself.
pub fn sign_in(exe: &Path) -> std::io::Result<std::process::Child> {
    Command::new(exe).args(["auth", "login", "--claudeai"]).creation_flags(NEW_CONSOLE).spawn()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions_and_cost_guard() {
        assert_eq!(version("2.1.353 (Claude Code)\n"), Some((2, 1, 353)));
        assert!(version("2.1.400-beta").unwrap() > MIN && version("2.0.999").unwrap() < MIN && version("oops").is_none());
        assert_eq!((join(&["VS Code"]), join(&["VS Code", "Cursor", "the terminal"])), ("VS Code".into(), "VS Code, Cursor and the terminal".into()));
        assert!(free(&serde_json::json!({"num_turns": 0, "total_cost_usd": 0})));
        assert!(!free(&serde_json::json!({"num_turns": 1, "total_cost_usd": 0.33})));
    }
}
