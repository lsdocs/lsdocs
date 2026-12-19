//! A plugin with commands, for `lsdocs <name>`'s tests: `echo-args`
//! prints each argument on its own line, `exit-with` exits with the code
//! given, `cat-stdin` copies stdin to stdout, and `show-cwd` prints the
//! directory it was run from and the project's root, and `echo-line`
//! prints `ready`, then copies one line of stdin to stdout. With
//! `TEST_COMMANDS_SHADOW` set it also offers `build`, which `lsdocs build`
//! shadows.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use lsdocs_plugin_sdk::{Context, Plugin};

fn main() -> ExitCode {
    let plugin = Plugin::new("test-commands", "0.1.0")
        .command(
            "echo-args",
            "Print each argument on its own line",
            |args: Vec<String>, _: PathBuf, _: &Context| {
                for arg in args {
                    println!("{arg}");
                }
                0
            },
        )
        .command(
            "exit-with",
            "Exit with the code given",
            |args: Vec<String>, _: PathBuf, _: &Context| {
                args.first().and_then(|a| a.parse().ok()).unwrap_or(1)
            },
        )
        .command(
            "cat-stdin",
            "Copy stdin to stdout",
            |_: Vec<String>, _: PathBuf, _: &Context| {
                let mut input = Vec::new();
                if std::io::stdin().read_to_end(&mut input).is_err() {
                    return 1;
                }
                let mut out = std::io::stdout();
                if out.write_all(&input).and_then(|()| out.flush()).is_err() {
                    return 1;
                }
                0
            },
        )
        .command(
            "echo-line",
            "Print ready, then copy one line of stdin to stdout",
            |_: Vec<String>, _: PathBuf, _: &Context| {
                let mut out = std::io::stdout();
                if writeln!(out, "ready").and_then(|()| out.flush()).is_err() {
                    return 1;
                }
                let mut line = String::new();
                if std::io::stdin().read_line(&mut line).is_err() {
                    return 1;
                }
                print!("{line}");
                0
            },
        )
        .command(
            "show-cwd",
            "Print the working directory and the project root",
            |_: Vec<String>, cwd: PathBuf, ctx: &Context| {
                println!("{}", cwd.display());
                println!("{}", ctx.project().root.clone().unwrap_or_default());
                0
            },
        );
    let plugin = if std::env::var_os("TEST_COMMANDS_SHADOW").is_some() {
        plugin.command(
            "build",
            "Shadowed",
            |_: Vec<String>, _: PathBuf, _: &Context| 0,
        )
    } else {
        plugin
    };
    lsdocs_plugin_sdk::main(plugin)
}
