//! `lsdocs serve`: build, serve the output over HTTP, and rebuild when
//! files change, reloading open pages.
//!
//! - **Watching** polls the project directory every [`POLL`] for changed
//!   modification times and sizes. Polling needs no platform support and
//!   also works on network and WSL mounts, where file events often do not
//!   arrive. The output directory, the cache and hidden directories are
//!   ignored.
//! - **Rebuilding** reuses one [`Session`], so plugins stay running and
//!   cached results stay in memory. A change to the config file, to a
//!   plugin's settings under `.config/`, or to another file a plugin read
//!   its settings from (its `config_files`, such as a theme directory's)
//!   starts a new session.
//! - **Serving** is a minimal HTTP/1.1 server for `GET` and `HEAD` of files
//!   in the output directory, for local development only. HTML responses
//!   get a small script that listens on [`RELOAD_PATH`] (server-sent
//!   events) and reloads the page after a rebuild changes any output.
//! - **Keys** (in a terminal, see [`crate::keys`]): `r` restarts the
//!   plugins and rebuilds, reloading open pages; `d` switches debug output;
//!   `h` lists the keys; `q` quits.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use lsdocs_config::{Config, Overrides};
use lsdocs_host::{BuildOptions, BuildReport, Builtins, Session};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;

use crate::keys::{self, Key, Keys};
use crate::log;

/// How often the project directory is checked for changes.
pub const POLL: Duration = Duration::from_millis(250);

/// The server-sent events endpoint pages listen on for reloads.
pub const RELOAD_PATH: &str = "/__lsdocs/reload";

/// Injected before `</body>` in served HTML pages.
const RELOAD_SCRIPT: &str =
    "<script>new EventSource(\"/__lsdocs/reload\").onmessage = () => location.reload();</script>\n";

/// Where to serve from.
#[derive(Debug, Clone)]
pub struct ServeOptions {
    /// Address to listen on.
    pub addr: SocketAddr,
    /// Build options, e.g. whether to use the cache.
    pub build: BuildOptions,
}

/// Runs `lsdocs serve` until interrupted.
pub async fn serve(
    config_path: &Path,
    overrides: &Overrides,
    builtins: &Builtins,
    options: &ServeOptions,
) -> Result<(), String> {
    // As dependencies are.
    let root = crate::project_root(config_path);
    let root = std::path::absolute(&root).unwrap_or(root);
    let load = || crate::load_config(config_path, overrides.clone());
    let mut session = Session::start(load()?, &root, builtins, &options.build)
        .await
        .map_err(|e| e.to_string())?;
    let output_dir = root.join(&session.config().output_dir);
    let config_dir = lsdocs_host::config_dir(&root);
    let began = SystemTime::now();
    let mut watched = snapshot(&root, &session);
    let mut config_state = ConfigState::take(config_path, &config_dir, &session);
    rebuild(&mut session).await;
    let ignore = ignored(&root, session.config());
    watched = watched.follow(&ignore, session.dependencies(), began);
    config_state.files = ConfigFiles::take(&session);

    let listener = TcpListener::bind(options.addr)
        .await
        .map_err(|e| format!("cannot listen on {}: {e}", options.addr))?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let (reload, _) = broadcast::channel(16);
    tokio::spawn(http(listener, output_dir.clone(), reload.clone()));
    let mut keys = Keys::start();
    // Printed, not logged: `--quiet` still shows where the website is.
    eprintln!(
        "serving {} at http://{addr}/ ({})",
        output_dir.display(),
        if keys.is_some() {
            "press h for help, q to quit"
        } else {
            "Ctrl+C to stop"
        }
    );

    loop {
        let key = tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            key = next_key(&mut keys) => key,
            () = tokio::time::sleep(POLL) => None,
        };
        let began;
        let changed = match key {
            Some(Key::Quit) => break,
            Some(Key::Help) => {
                eprint!("{}", keys::help(log::debug_on()));
                continue;
            }
            Some(Key::Debug) => {
                let on = log::toggle_debug();
                eprintln!("debug output {}", if on { "on" } else { "off" });
                continue;
            }
            Some(Key::Rebuild) => {
                tracing::info!("restarting plugins");
                began = SystemTime::now();
                watched = snapshot(&root, &session);
                config_state = ConfigState::take(config_path, &config_dir, &session);
                // Reload pages even if no output changed: the reader
                // asked for it.
                restart(&mut session, load, &root, builtins, options).await;
                // The new plugins may read other files (a new template).
                config_state.files = ConfigFiles::take(&session);
                true
            }
            None => {
                if snapshot(&root, &session) == watched
                    && ConfigState::take(config_path, &config_dir, &session) == config_state
                {
                    continue;
                }
                // Let a burst of saves settle before rebuilding. Taken
                // before building, so saves during the build rebuild again.
                tokio::time::sleep(POLL).await;
                began = SystemTime::now();
                watched = snapshot(&root, &session);
                let config_now = ConfigState::take(config_path, &config_dir, &session);
                if config_now == config_state {
                    rebuild(&mut session).await
                } else {
                    config_state = config_now;
                    tracing::info!("config changed; restarting plugins");
                    let changed = restart(&mut session, load, &root, builtins, options).await;
                    config_state.files = ConfigFiles::take(&session);
                    changed
                }
            }
        };
        let ignore = ignored(&root, session.config());
        watched = watched.follow(&ignore, session.dependencies(), began);
        if changed {
            let _ = reload.send(());
        }
    }
    drop(keys);
    session.stop().await;
    Ok(())
}

/// The watched files' state, for `session`.
fn snapshot(root: &Path, session: &Session) -> Snapshot {
    Snapshot::take(
        root,
        &ignored(root, session.config()),
        session.dependencies(),
    )
}

/// The next key command, or never if keys are not read (any more).
async fn next_key(keys: &mut Option<Keys>) -> Option<Key> {
    let Some(reader) = keys else {
        return std::future::pending().await;
    };
    match reader.next().await {
        Some(key) => Some(key),
        None => {
            // The reader stopped; restore the terminal and stop asking.
            *keys = None;
            std::future::pending().await
        }
    }
}

/// Loads the config, starts a new session with it and builds; on success
/// the old session is stopped. Returns whether any output changed.
async fn restart(
    session: &mut Session,
    load: impl Fn() -> Result<Config, String>,
    root: &Path,
    builtins: &Builtins,
    options: &ServeOptions,
) -> bool {
    let config = match load() {
        Ok(config) => config,
        Err(e) => {
            tracing::error!("{e}");
            return false;
        }
    };
    match Session::start(config, root, builtins, &options.build).await {
        Ok(new) => {
            std::mem::replace(session, new).stop().await;
            rebuild(session).await
        }
        Err(e) => {
            tracing::error!("{e}");
            false
        }
    }
}

/// Builds and reports; returns whether any output changed.
async fn rebuild(session: &mut Session) -> bool {
    let started = std::time::Instant::now();
    match session.build().await {
        Ok(report) => {
            print_report(&report);
            tracing::info!(
                "rebuilt in {} ms: {} file(s) changed{}",
                started.elapsed().as_millis(),
                report.changed.len(),
                match report.cached {
                    0 => String::new(),
                    n => format!(", {n} result(s) from the cache"),
                }
            );
            !report.changed.is_empty()
        }
        Err(e) => {
            tracing::error!("{e}");
            false
        }
    }
}

fn print_report(report: &BuildReport) {
    crate::diagnostics::print(report);
}

/// Directories the watcher skips: the output directory and the cache.
/// Hidden entries are skipped too.
fn ignored(root: &Path, config: &Config) -> Vec<PathBuf> {
    vec![
        root.join(&config.output_dir),
        root.join(lsdocs_host::CACHE_DIR),
    ]
}

/// A file's modification time and size, if it exists.
fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// A file's modification time and size.
type Stamp = (SystemTime, u64);

/// How much earlier than the clock a file system may say a file was
/// written.
const COARSE: Duration = Duration::from_millis(50);

/// Modification times and sizes of every watched file.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    /// Those under the project directory.
    files: BTreeMap<PathBuf, Stamp>,
    /// The files the last build depended on, which may be elsewhere, such as
    /// the code of generated API pages. A missing one counts as watched too,
    /// so creating it rebuilds.
    dependencies: BTreeMap<PathBuf, Option<Stamp>>,
}

impl Snapshot {
    fn take(root: &Path, ignore: &[PathBuf], dependencies: &BTreeSet<PathBuf>) -> Self {
        fn walk(dir: &Path, ignore: &[PathBuf], out: &mut BTreeMap<PathBuf, Stamp>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let hidden = entry.file_name().to_string_lossy().starts_with('.');
                if hidden || ignore.iter().any(|i| path.starts_with(i)) {
                    continue;
                }
                match entry.file_type() {
                    Ok(t) if t.is_dir() => walk(&path, ignore, out),
                    Ok(_) => {
                        if let Some(stamp) = stamp(&path) {
                            out.insert(path, stamp);
                        }
                    }
                    Err(_) => {}
                }
            }
        }
        let mut files = BTreeMap::new();
        walk(root, ignore, &mut files);
        let dependencies = watched(dependencies, ignore)
            .map(|path| (path.clone(), stamp(path)))
            .collect();
        Self {
            files,
            dependencies,
        }
    }

    /// This one, taken before a build that began at `began`, with what that
    /// build depended on: what was not watched before is as it is now,
    /// unless it was written since.
    fn follow(
        mut self,
        ignore: &[PathBuf],
        dependencies: &BTreeSet<PathBuf>,
        began: SystemTime,
    ) -> Self {
        let state = |path: &PathBuf| {
            if let Some(before) = self.dependencies.get(path) {
                return *before;
            }
            if let Some(before) = self.files.get(path) {
                return Some(*before);
            }
            // No file is as one written since, so it reads as changed.
            let late = |(at, _): &Stamp| *at + COARSE >= began;
            stamp(path).map(|now| {
                if late(&now) {
                    (SystemTime::UNIX_EPOCH, u64::MAX)
                } else {
                    now
                }
            })
        };
        self.dependencies = watched(dependencies, ignore)
            .map(|path| (path.clone(), state(path)))
            .collect();
        self
    }
}

/// The `dependencies` but for the directories in one to `ignore`: a build
/// changes their lists itself. A file there may be a source.
fn watched<'a>(
    dependencies: &'a BTreeSet<PathBuf>,
    ignore: &'a [PathBuf],
) -> impl Iterator<Item = &'a PathBuf> {
    let own = |path: &Path| ignore.iter().any(|dir| path.starts_with(dir)) && path.is_dir();
    dependencies.iter().filter(move |path| !own(path))
}

/// The project config, every plugin's settings under `.config/`, and the
/// other files (and directories) plugins read settings from, such as a
/// theme directory's: a change to any restarts the plugins, which read
/// their settings at startup.
#[derive(Debug, PartialEq, Eq)]
struct ConfigState {
    project: (Option<(SystemTime, u64)>, Snapshot),
    files: ConfigFiles,
}

/// Stamps of the files (and directories) a session's plugins read their
/// settings from. A directory's stamp changes as entries are added or
/// removed.
#[derive(Debug, PartialEq, Eq)]
struct ConfigFiles(Vec<(PathBuf, Option<(SystemTime, u64)>)>);

impl ConfigFiles {
    fn take(session: &Session) -> Self {
        Self(
            session
                .config_files()
                .into_iter()
                .map(|path| {
                    let stamp = stamp(&path);
                    (path, stamp)
                })
                .collect(),
        )
    }
}

impl ConfigState {
    fn take(config_path: &Path, config_dir: &Path, session: &Session) -> Self {
        Self {
            project: (
                stamp(config_path),
                Snapshot::take(config_dir, &[], &BTreeSet::new()),
            ),
            files: ConfigFiles::take(session),
        }
    }
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

/// Accepts connections forever, serving files from `dir`.
async fn http(listener: TcpListener, dir: PathBuf, reload: broadcast::Sender<()>) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let dir = dir.clone();
        let reload = reload.subscribe();
        tokio::spawn(async move {
            if let Err(e) = handle(stream, &dir, reload).await {
                tracing::debug!("http: {e}");
            }
        });
    }
}

/// A parsed request line.
#[derive(Debug, PartialEq, Eq)]
struct Request {
    method: String,
    path: String,
}

/// Parses the request line of an HTTP/1.x request head.
fn parse_request(head: &str) -> Option<Request> {
    let line = head.lines().next()?;
    let mut parts = line.split(' ');
    let method = parts.next()?.to_owned();
    let target = parts.next()?;
    parts.next().filter(|v| v.starts_with("HTTP/1."))?;
    let path = target.split(['?', '#']).next().unwrap_or("/");
    Some(Request {
        method,
        path: lsdocs_plugin_sdk::links::percent_decode(path),
    })
}

/// The file under `dir` that `path` names: `/` and directories mean their
/// `index.html`. `None` for paths that try to leave `dir`.
fn resolve(dir: &Path, path: &str) -> Option<PathBuf> {
    let mut file = dir.to_path_buf();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        if part == "." || part == ".." || part.contains(['\\', ':']) {
            return None;
        }
        file.push(part);
    }
    if file.is_dir() {
        file.push("index.html");
    }
    Some(file)
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "xml" => "application/xml",
        "txt" | "md" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "wasm" => "application/wasm",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

/// `html` with the reload script added before its last `</body>`, or at
/// the end if it has none.
fn inject(html: &[u8]) -> Vec<u8> {
    let at = html
        .windows(7)
        .rposition(|w| w.eq_ignore_ascii_case(b"</body>"))
        .unwrap_or(html.len());
    let mut out = Vec::with_capacity(html.len() + RELOAD_SCRIPT.len());
    out.extend_from_slice(&html[..at]);
    out.extend_from_slice(RELOAD_SCRIPT.as_bytes());
    out.extend_from_slice(&html[at..]);
    out
}

async fn respond(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
    head_only: bool,
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    if !head_only {
        stream.write_all(body).await?;
    }
    stream.shutdown().await
}

async fn handle(
    mut stream: TcpStream,
    dir: &Path,
    mut reload: broadcast::Receiver<()>,
) -> std::io::Result<()> {
    // Read the request head (the body of a GET is ignored).
    let mut head = Vec::new();
    let mut buf = [0u8; 2048];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        if head.len() > 16 * 1024 {
            return respond(
                &mut stream,
                "431 Request Header Fields Too Large",
                "text/plain",
                b"",
                false,
            )
            .await;
        }
        let n = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut buf))
            .await
            .map_err(|_| std::io::Error::other("timed out reading the request"))??;
        if n == 0 {
            return Ok(());
        }
        head.extend_from_slice(&buf[..n]);
    }
    let Some(request) = parse_request(&String::from_utf8_lossy(&head)) else {
        return respond(
            &mut stream,
            "400 Bad Request",
            "text/plain",
            b"bad request\n",
            false,
        )
        .await;
    };
    let head_only = request.method == "HEAD";
    if request.method != "GET" && !head_only {
        return respond(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain",
            b"",
            false,
        )
        .await;
    }
    if request.path == RELOAD_PATH {
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
                  Cache-Control: no-store\r\nConnection: keep-alive\r\n\r\n: connected\n\n",
            )
            .await?;
        loop {
            match reload.recv().await {
                Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => {
                    stream.write_all(b"data: reload\n\n").await?;
                }
                Err(broadcast::error::RecvError::Closed) => return Ok(()),
            }
        }
    }
    let file = resolve(dir, &request.path).filter(|f| f.is_file());
    let Some(file) = file else {
        return respond(
            &mut stream,
            "404 Not Found",
            "text/html; charset=utf-8",
            &inject(b"<!doctype html><title>Not found</title><h1>Not found</h1>\n"),
            head_only,
        )
        .await;
    };
    let body = tokio::fs::read(&file).await?;
    let content_type = content_type(&file);
    let body = if content_type.starts_with("text/html") {
        inject(&body)
    } else {
        body
    };
    respond(&mut stream, "200 OK", content_type, &body, head_only).await
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn request_lines() {
        assert_eq!(
            parse_request("GET /guide/a%20b.html?x=1 HTTP/1.1\r\nHost: x\r\n\r\n"),
            Some(Request {
                method: "GET".into(),
                path: "/guide/a b.html".into()
            })
        );
        assert_eq!(parse_request("GET /\r\n"), None);
        assert_eq!(parse_request("nonsense"), None);
    }

    #[test]
    fn paths_stay_in_the_output_directory() {
        let dir = std::env::temp_dir().join(format!("lsdocs-serve-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("guide")).unwrap();
        assert_eq!(resolve(&dir, "/"), Some(dir.join("index.html")));
        assert_eq!(
            resolve(&dir, "/guide/"),
            Some(dir.join("guide").join("index.html"))
        );
        assert_eq!(
            resolve(&dir, "/a/b.html"),
            Some(dir.join("a").join("b.html"))
        );
        assert_eq!(resolve(&dir, "/../secret"), None);
        assert_eq!(resolve(&dir, "/a/..\\..\\x"), None);
        assert_eq!(resolve(&dir, "/C:/x"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_reload_script_goes_before_the_body_end() {
        let out = String::from_utf8(inject(b"<body><p>hi</p></BODY></html>")).unwrap();
        assert!(out.starts_with("<body><p>hi</p><script>"), "{out}");
        assert!(out.ends_with("</script>\n</BODY></html>"), "{out}");
        let bare = String::from_utf8(inject(b"<p>x</p>")).unwrap();
        assert!(bare.starts_with("<p>x</p><script>"), "{bare}");
    }

    /// What a build newly depends on is no change by itself; what was saved
    /// while it ran is one.
    #[test]
    fn new_dependencies_are_no_change() {
        let dir = std::env::temp_dir().join(format!("lsdocs-follow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (root, out) = (dir.join("project"), dir.join("project/site"));
        std::fs::create_dir_all(&out).unwrap();
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        std::fs::write(root.join("a.md"), "a").unwrap();
        std::fs::write(dir.join("lib/a.py"), "a").unwrap();
        let ignore = vec![out.clone()];
        let known = BTreeSet::from([dir.join("old.py")]);
        let before = Snapshot::take(&root, &ignore, &known);
        let later = SystemTime::now() + Duration::from_secs(60);
        let deps = BTreeSet::from([
            dir.join("lib/a.py"),
            dir.join("lib/missing.py"),
            root.join("a.md"),
            out.clone(),
            out.join("own.py"),
        ]);
        let now = || Snapshot::take(&root, &ignore, &deps);
        assert_ne!(now(), before);
        let followed = before.clone().follow(&ignore, &deps, later);
        assert!(!followed.dependencies.contains_key(&out));
        assert!(followed.dependencies.contains_key(&out.join("own.py")));
        assert_eq!(now(), followed);
        // Written since the build began.
        assert_ne!(
            now(),
            before
                .clone()
                .follow(&ignore, &deps, SystemTime::UNIX_EPOCH)
        );
        std::fs::write(dir.join("lib/missing.py"), "").unwrap();
        assert_ne!(now(), followed);
        std::fs::remove_file(dir.join("lib/missing.py")).unwrap();
        // Changed while it was built, and known before.
        std::fs::write(root.join("a.md"), "other").unwrap();
        assert_ne!(now(), before.follow(&ignore, &deps, later));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn snapshots_see_changes_and_skip_ignored_dirs() {
        let dir = std::env::temp_dir().join(format!("lsdocs-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        std::fs::create_dir_all(dir.join("site")).unwrap();
        std::fs::write(dir.join("docs/a.md"), "a").unwrap();
        let ignore = [dir.join("site")];
        let none = BTreeSet::new();
        let before = Snapshot::take(&dir, &ignore, &none);
        std::fs::write(dir.join("site/out.html"), "ignored").unwrap();
        std::fs::write(dir.join(".hidden"), "ignored").unwrap();
        assert_eq!(Snapshot::take(&dir, &ignore, &none), before);
        std::fs::write(dir.join("docs/a.md"), "a longer text").unwrap();
        assert_ne!(Snapshot::take(&dir, &ignore, &none), before);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
