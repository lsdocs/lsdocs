//! `lsdocs <name> [args...]` runs a command of one of the project's
//! plugins, and `lsdocs commands` lists them; run on the
//! `command_plugin` example.
#![allow(clippy::unwrap_used)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;

const LSDOCS: &str = env!("CARGO_BIN_EXE_lsdocs");

/// The built `command_plugin` example (built here: `cargo test` alone
/// does not build examples, and cargo decides where they go).
fn example() -> &'static PathBuf {
    static EXAMPLE: OnceLock<PathBuf> = OnceLock::new();
    EXAMPLE.get_or_init(|| {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let out = Command::new(cargo)
            .args(["build", "-q", "-p", "lsdocs", "--example", "command_plugin"])
            .arg("--message-format=json")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .find(|m| m["target"]["name"] == "command_plugin" && m["executable"].is_string())
            .map(|m| PathBuf::from(m["executable"].as_str().unwrap()))
            .unwrap()
    })
}

/// A plugin entry running the example.
fn entry(name: &str) -> String {
    format!(
        "\n[[plugins]]\nname = \"{name}\"\ncommand = ['{}']\n",
        example().display()
    )
}

/// A temp project with `extra` appended to its config, and a `docs/`.
fn project(label: &str, entries: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lsdocs-cmd-{}-{label}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("docs")).unwrap();
    std::fs::write(dir.join("lsdocs.toml"), entries).unwrap();
    dir
}

fn lsdocs_in(dir: &Path, args: &[&str], stdin: Option<&str>) -> Output {
    let mut child = Command::new(LSDOCS)
        .args(args)
        .current_dir(dir)
        .env_remove("LSDOCS_LOG")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    if let Some(text) = stdin {
        input.write_all(text.as_bytes()).unwrap();
    }
    drop(input);
    child.wait_with_output().unwrap()
}

fn lines(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::to_owned)
        .collect()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn a_command_runs() {
    let dir = project("runs", &entry("cmds"));
    let out = lsdocs_in(&dir, &["echo-args", "a", "b"], None);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(lines(&out.stdout), ["a", "b"]);
}

#[test]
fn args_are_forwarded_untouched() {
    let dir = project("args", &entry("cmds"));
    let out = lsdocs_in(&dir, &["echo-args", "--help", "--config", "x", "-v"], None);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(lines(&out.stdout), ["--help", "--config", "x", "-v"]);
}

#[test]
fn stdin_reaches_the_command() {
    let dir = project("stdin", &entry("cmds"));
    let out = lsdocs_in(&dir, &["cat-stdin"], Some("x"));
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "x");
}

#[test]
fn exit_codes_are_clamped() {
    let dir = project("codes", &entry("cmds"));
    assert_eq!(
        lsdocs_in(&dir, &["exit-with", "7"], None).status.code(),
        Some(7)
    );
    assert_eq!(
        lsdocs_in(&dir, &["exit-with", "300"], None).status.code(),
        Some(1)
    );
    assert_eq!(
        lsdocs_in(&dir, &["exit-with", "-1"], None).status.code(),
        Some(1)
    );
}

#[test]
fn cwd_is_the_users() {
    let dir = project("cwd", &entry("cmds"));
    let docs = dir.join("docs");
    let out = lsdocs_in(&docs, &["show-cwd"], None);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let printed = lines(&out.stdout);
    let same =
        |a: &str, b: &Path| std::fs::canonicalize(a).unwrap() == std::fs::canonicalize(b).unwrap();
    assert!(same(&printed[0], &docs), "{printed:?}");
    assert!(same(&printed[1], &dir), "{printed:?}");
}

#[test]
fn commands_lists_them() {
    let dir = project("list", &entry("cmds"));
    let out = lsdocs_in(&dir, &["commands"], None);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find(|l| l.contains("echo-args")).unwrap();
    assert!(
        line.contains("Print each argument on its own line"),
        "{text}"
    );
    assert!(line.contains("cmds"), "{text}");
}

#[test]
fn unknown_name() {
    let dir = project("unknown", &entry("cmds"));
    let out = lsdocs_in(&dir, &["nope"], None);
    assert_eq!(out.status.code(), Some(2));
    let err = stderr(&out);
    assert!(
        err.contains("no plugin of this project offers `nope`"),
        "{err}"
    );
    assert!(err.contains("lsdocs commands"), "{err}");
}

#[test]
fn outside_a_project() {
    let dir = std::env::temp_dir().join(format!("lsdocs-cmd-{}-outside", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // A temp dir may sit below a project of the machine's; this test needs
    // none above it.
    if dir
        .ancestors()
        .skip(1)
        .any(|d| d.join("lsdocs.toml").is_file())
    {
        return;
    }
    let out = lsdocs_in(&dir, &["echo-args"], None);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        stderr(&out).contains(
            "not in an lsdocs project (no lsdocs.toml); run the plugin's executable directly, \
             e.g. `lsdocs-parser-rst rst-linter`"
        ),
        "{}",
        stderr(&out)
    );
}

#[test]
fn two_plugins_clash() {
    let dir = project("clash", &format!("{}{}", entry("one"), entry("two")));
    let out = lsdocs_in(&dir, &["echo-args", "a"], None);
    assert_eq!(out.status.code(), Some(2));
    let err = stderr(&out);
    assert!(err.contains("one") && err.contains("two"), "{err}");
}

#[test]
fn a_failing_plugin_does_not_block_others() {
    let broken = "\n[[plugins]]\nname = \"broken\"\ncommand = ['no-such-program-xyz']\n";
    let dir = project("broken", &format!("{}{broken}", entry("cmds")));
    let out = lsdocs_in(&dir, &["echo-args", "a"], None);
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(lines(&out.stdout), ["a"]);
    let err = stderr(&out);
    assert!(err.contains("warning") && err.contains("broken"), "{err}");
}

#[test]
fn a_shadowed_command_is_warned() {
    let dir = project("shadow", &entry("cmds"));
    let out = Command::new(LSDOCS)
        .arg("commands")
        .current_dir(&dir)
        .env_remove("LSDOCS_LOG")
        .env("TEST_COMMANDS_SHADOW", "1")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    let err = stderr(&out);
    assert!(
        err.contains("`build`") && err.contains("cannot be reached"),
        "{err}"
    );
}

/// Ctrl+C (SIGINT) while a plugin's command runs is the plugin's to
/// handle: lsdocs keeps waiting and exits with the command's code.
#[cfg(unix)]
#[test]
fn sigint_waits_for_the_command() {
    use std::io::{BufRead, BufReader};

    let dir = project("sigint", &entry("test"));
    let mut child = Command::new(LSDOCS)
        .arg("echo-line")
        .current_dir(&dir)
        .env_remove("LSDOCS_LOG")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    assert_eq!(line, "ready\n");
    let sent = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(sent.success());
    std::thread::sleep(std::time::Duration::from_millis(300));
    let early = child.try_wait().unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(b"after\n").ok();
    drop(input);
    let status = child.wait().unwrap();
    assert!(early.is_none(), "lsdocs ended on SIGINT: {early:?}");
    let mut rest = String::new();
    std::io::Read::read_to_string(&mut stdout, &mut rest).unwrap();
    assert_eq!(rest, "after\n");
    assert_eq!(status.code(), Some(0));
}

/// Ctrl+C in a terminal reaches the whole process group: a plugin that
/// does not handle it dies, and lsdocs exits quietly with 130 (128 +
/// SIGINT), as a shell expects of an interrupted program.
#[cfg(unix)]
#[test]
fn sigint_to_the_group_exits_130() {
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::CommandExt;

    let dir = project("sigint-group", &entry("test"));
    let mut child = Command::new(LSDOCS)
        .arg("echo-line")
        .current_dir(&dir)
        .env_remove("LSDOCS_LOG")
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    assert_eq!(line, "ready\n");
    let group = format!("-{}", child.id());
    let sent = Command::new("kill")
        .args(["-INT", "--", &group])
        .status()
        .unwrap();
    assert!(sent.success());
    let out = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(130), "{stderr}");
    assert!(!stderr.contains("error"), "{stderr}");
}
