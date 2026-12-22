//! Turning raw process names into things a developer recognises:
//! app families ("Chrome", "WSL", "Rust toolchain"), what a node/python process
//! is actually running ("vite", "jest", "mcp-server-x"), and which repo it works in.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Lower-case image name without ".exe".
pub fn stem(name: &str) -> String {
    let n = name.to_ascii_lowercase();
    n.strip_suffix(".exe").map(str::to_string).unwrap_or(n)
}

/// Processes that only ever work for another app; we charge them to their parent.
pub fn is_helper(stem: &str) -> bool {
    matches!(stem, "msedgewebview2" | "conhost" | "crashpad_handler" | "werfault" | "dllhost")
}

/// Processes whose working directory says which project they belong to.
pub fn is_dev(stem: &str) -> bool {
    matches!(
        stem,
        "node" | "python" | "pythonw" | "py" | "claude" | "cargo" | "rustc" | "rust-analyzer" | "git"
            | "dotnet" | "java" | "javaw" | "go" | "gopls" | "bun" | "deno" | "pwsh" | "powershell"
            | "bash" | "sh" | "zsh" | "cmd" | "uv" | "uvicorn" | "pytest" | "esbuild" | "docker"
            | "kubectl" | "msbuild" | "vbcscompiler" | "make" | "cmake" | "ninja" | "cl" | "link"
            | "gradle" | "mvn" | "terraform" | "codex" | "gh"
    )
}

/// Family label for app grouping.
pub fn family(stem: &str, original: &str) -> String {
    let f = match stem {
        "chrome" => "Chrome",
        "msedge" => "Edge",
        "firefox" => "Firefox",
        "brave" => "Brave",
        "code" => "VS Code",
        "code - insiders" => "VS Code Insiders",
        "cursor" => "Cursor",
        "claude" => "Claude",
        "sentio" | "sentio-cli" => "Sentio",
        "node" => "Node.js",
        "python" | "pythonw" | "py" => "Python",
        "vmmem" | "vmmemwsl" | "wslservice" | "wslhost" | "wsl" | "wslrelay" | "vmcompute" | "vmwp" => "WSL / VM",
        "com.docker.backend" | "com.docker.build" | "docker desktop" | "dockerd" | "docker" | "com.docker.service" => "Docker",
        "msmpeng" | "nissrv" | "mpdefendercoreservice" | "securityhealthservice" | "smartscreen" | "mssense"
        | "sensendr" | "sensecncproxy" | "senseir" | "sensece" | "sensetvm" => "Defender",
        "elastic-endpoint" | "elastic-agent" | "filebeat" | "metricbeat" | "osquerybeat" => "Elastic security",
        "searchindexer" | "searchprotocolhost" | "searchfilterhost" => "Search indexer",
        "ms-teams" | "msteams" | "teams" => "Teams",
        "outlook" | "olk" => "Outlook",
        "svchost" => "Windows services",
        "system" | "registry" | "secure system" | "smss" | "csrss" | "wininit" | "services" | "lsass" => "Windows core",
        "memory compression" => "Memory compression",
        "dwm" => "Desktop compositor",
        "explorer" => "Explorer",
        "windowsterminal" | "openconsole" => "Terminal",
        "pwsh" | "powershell" => "PowerShell",
        "bash" | "sh" | "mintty" | "zsh" => "Bash",
        "cmd" => "cmd",
        "git" | "git-remote-https" | "git-lfs" => "Git",
        "cargo" | "rustc" | "rust-analyzer" | "rustup" => "Rust toolchain",
        "dotnet" | "msbuild" | "vbcscompiler" => ".NET",
        "java" | "javaw" => "Java",
        "go" | "gopls" => "Go",
        "cl" | "link" | "cmake" | "ninja" | "make" => "C/C++ build",
        "forticlient" | "fortitray" | "fcdblog" | "fortissoagent" | "fcappdb" | "scheduler" | "fortisslvpndaemon" => "FortiClient",
        "onedrive" => "OneDrive",
        "slack" => "Slack",
        "zoom" => "Zoom",
        "msedgewebview2" => "WebView2",
        "searchhost" | "startmenuexperiencehost" | "shellexperiencehost" | "textinputhost" | "widgets" => "Windows shell",
        _ => "",
    };
    if f.is_empty() {
        original.strip_suffix(".exe").or_else(|| original.strip_suffix(".EXE")).unwrap_or(original).to_string()
    } else {
        f.to_string()
    }
}

const TOOLS: &[&str] = &[
    "vite", "next", "nuxt", "webpack", "rollup", "esbuild", "tsc", "tsserver", "jest", "vitest", "mocha",
    "playwright", "cypress", "eslint", "prettier", "nodemon", "ts-node", "tsx", "turbo", "nx", "storybook",
    "uvicorn", "gunicorn", "celery", "pytest", "jupyter", "streamlit", "flask", "django", "manage.py",
    "typescript-language-server", "pyright", "pylance", "copilot", "prisma",
];

/// What a runtime process is running, from its command line: "vite", "jest",
/// "mcp-server-github", "manage.py runserver"... Returns None when unclear.
pub fn context(stem: &str, cmdline: &str) -> Option<String> {
    // Electron/Chromium helpers (Claude desktop, Edge, Teams, VS Code): name the role.
    if let Some(i) = cmdline.find("--type=") {
        let ty: String = cmdline[i + 7..].chars().take_while(|c| !c.is_whitespace() && *c != '"').collect();
        if let Some(j) = cmdline.find("--utility-sub-type=") {
            let sub: String = cmdline[j + 19..].chars().take_while(|c| !c.is_whitespace() && *c != '"').collect();
            let last = sub.rsplit('.').next().unwrap_or(&sub).to_string();
            return Some(format!("{ty}: {last}"));
        }
        return Some(ty);
    }
    // Claude Code sessions carry long JSON settings in their arguments; their
    // project (cwd) already says what they are.
    if stem == "claude" {
        return None;
    }
    let args: Vec<String> = split_args(cmdline)
        .into_iter()
        .filter(|a| !a.contains('{') && !a.contains('[') && !a.contains('='))
        .collect();
    if args.len() < 2 {
        return None;
    }
    let rest = &args[1..];
    let lower: Vec<String> = rest.iter().map(|a| a.to_ascii_lowercase().replace('/', "\\")).collect();

    // MCP servers are common under Claude: name them precisely. Only look at
    // package or path arguments, never flags such as --deniedMcpServers.
    for a in lower.iter().filter(|a| !a.starts_with('-') && (a.contains('\\') || a.contains('@') || a.ends_with("js"))) {
        if let Some(i) = a.find("mcp") {
            let tail = &a[a[..i].rfind('\\').map(|j| j + 1).unwrap_or(0)..];
            let name = tail.trim_end_matches(".js").trim_end_matches(".mjs").trim_end_matches(".cjs");
            let name = name.split('\\').next().unwrap_or(name);
            if !name.is_empty() && name.len() < 48 {
                return Some(name.to_string());
            }
        }
    }
    for a in &lower {
        if let Some(i) = a.rfind("node_modules\\") {
            let after = &a[i + 13..];
            let mut parts = after.split('\\');
            let first = parts.next().unwrap_or("");
            let pkg = if first == ".bin" {
                parts.next().unwrap_or("").to_string()
            } else if first.starts_with('@') {
                format!("{first}/{}", parts.next().unwrap_or(""))
            } else {
                first.to_string()
            };
            if !pkg.is_empty() {
                return Some(pkg);
            }
        }
    }
    for a in &lower {
        let base = a.rsplit('\\').next().unwrap_or(a);
        let base = base.trim_end_matches(".js").trim_end_matches(".cmd").trim_end_matches(".exe");
        if TOOLS.contains(&base) {
            return Some(base.to_string());
        }
    }
    match stem {
        "python" | "pythonw" | "py" | "uv" => {
            if let Some(i) = lower.iter().position(|a| a == "-m") {
                return lower.get(i + 1).cloned();
            }
            lower.iter().find(|a| a.ends_with(".py")).map(|a| a.rsplit('\\').next().unwrap_or(a).to_string())
        }
        "node" | "bun" | "deno" => lower
            .iter()
            .find(|a| !a.starts_with('-') && (a.ends_with(".js") || a.ends_with(".mjs") || a.ends_with(".cjs") || a.ends_with(".ts")))
            .map(|a| a.rsplit('\\').next().unwrap_or(a).to_string()),
        "cargo" | "git" | "dotnet" | "go" | "docker" | "gh" | "npm" => {
            lower.iter().find(|a| !a.starts_with('-')).map(|a| a.chars().take(24).collect())
        }
        _ => None,
    }
}

fn split_args(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in cmd.chars() {
        match c {
            '"' => quoted = !quoted,
            ' ' | '\t' if !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
        if out.len() > 40 {
            break;
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Maps a working directory to a project name, with a per-directory cache so the
/// filesystem is touched once per new directory, never per tick.
pub struct ProjectResolver {
    cache: HashMap<String, Option<String>>,
    home: PathBuf,
}

impl ProjectResolver {
    pub fn new() -> Self {
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
        Self { cache: HashMap::new(), home }
    }

    pub fn resolve(&mut self, cwd: &str) -> Option<String> {
        let key = cwd.to_ascii_lowercase();
        if let Some(v) = self.cache.get(&key) {
            return v.clone();
        }
        let v = self.compute(Path::new(cwd));
        if self.cache.len() > 4000 {
            self.cache.clear();
        }
        self.cache.insert(key, v.clone());
        v
    }

    fn compute(&self, cwd: &Path) -> Option<String> {
        let lower = cwd.to_string_lossy().to_ascii_lowercase();
        if lower.starts_with("c:\\windows") || lower.starts_with("c:\\program files") || lower.is_empty() {
            return None;
        }
        let mut dir = Some(cwd);
        while let Some(d) = dir {
            let git = d.join(".git");
            if git.is_dir() {
                return Some(name_for_root(d));
            }
            if git.is_file() {
                // A worktree: name it "<repo> ▸ <worktree>".
                let leaf = file_name(d);
                if let Ok(txt) = std::fs::read_to_string(&git) {
                    let gitdir = txt.trim().trim_start_matches("gitdir:").trim().replace('/', "\\");
                    let parts: Vec<&str> = gitdir.split('\\').collect();
                    if let Some(i) = parts.iter().position(|p| p.eq_ignore_ascii_case(".git"))
                        && i > 0 {
                            return Some(format!("{} ▸ {}", parts[i - 1], leaf));
                        }
                }
                return Some(name_for_root(d));
            }
            if d == self.home || d.parent().is_none() {
                break;
            }
            dir = d.parent();
        }
        // No repo: a folder under home still names the work well enough.
        if cwd != self.home && cwd.starts_with(&self.home) && cwd.parent().is_some() {
            let rel = cwd.strip_prefix(&self.home).ok()?;
            let comps: Vec<_> = rel.components().collect();
            if comps.len() >= 2 {
                return Some(file_name(cwd));
            }
        }
        None
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| p.to_string_lossy().to_string())
}

fn name_for_root(d: &Path) -> String {
    let leaf = file_name(d);
    if let Some(parent) = d.parent() {
        let pn = file_name(parent);
        if let Some(base) = pn.strip_suffix(".worktrees") {
            return format!("{base} ▸ {leaf}");
        }
        if pn == "worktrees"
            && let Some(gp) = parent.parent().and_then(|p| p.parent()) {
                return format!("{} ▸ {leaf}", file_name(gp));
            }
    }
    leaf
}
