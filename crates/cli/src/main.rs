//! The lsdocs command-line interface.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use lsdocs_config::{Config, Overrides, Versioning};
use lsdocs_host::{BuildOptions, Builtins};
mod commands;
mod diagnostics;
mod keys;
mod lint;
mod log;
mod serve;
mod shapes;

/// A documentation processor with language-agnostic plugins.
#[derive(Debug, Parser)]
#[command(
    name = "lsdocs",
    version,
    after_help = "In a project, `lsdocs <name> [args...]` runs a command of one of its \
                  plugins (`lsdocs commands` lists them)."
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,

    /// Show more detail (`-v` debug, `-vv` trace). `LSDOCS_LOG` overrides
    /// `-v` and `-q`.
    #[arg(short, long, action = clap::ArgAction::Count, global = true)]
    verbose: u8,

    /// Show only warnings and errors, not progress.
    #[arg(short, long, global = true, conflicts_with = "verbose")]
    quiet: bool,

    /// Log every protocol message exchanged with plugins, as JSON.
    #[arg(long, global = true)]
    trace_rpc: bool,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Build the project's documentation.
    Build {
        /// Path to the config file. Paths in it are relative to its directory.
        #[arg(short, long, default_value = "lsdocs.toml", global = true)]
        config: PathBuf,
        /// Override `build.source_dir`.
        #[arg(long, global = true)]
        source_dir: Option<String>,
        /// Override `build.output_dir`.
        #[arg(long, global = true)]
        output_dir: Option<String>,
        /// Override `site.base_url`.
        #[arg(long, global = true)]
        base_url: Option<String>,
        /// Don't reuse or store results in the build cache
        /// (`.lsdocs-cache/` next to the config), plugins' own included, but
        /// not what they downloaded.
        #[arg(long, global = true)]
        no_cache: bool,
        /// Fail the build if there is any warning (after building
        /// everything).
        #[arg(short = 'W', long, global = true)]
        fail_on_warning: bool,
        /// What to make, by name: `html`, or another format that one of the
        /// project's plugins renders. Several, separated by commas, are
        /// made at the same time.
        #[arg(
            long,
            global = true,
            value_delimiter = ',',
            default_value = "html",
            value_name = "NAMES"
        )]
        format: Vec<String>,
        /// Print the order the hooks run in and exit; builds nothing. Of
        /// one format.
        #[arg(long, global = true)]
        graph: bool,
        /// What to build instead of the plain project.
        #[command(subcommand)]
        target: Option<BuildTarget>,
    },
    /// List the project's lint findings and parser problems, at their own
    /// severity. Runs the build up to render; writes no output. Exits with
    /// 1 when something at `--level` or above is listed, 2 when the build
    /// fails.
    Lint {
        /// Files and directories whose findings are listed (and fixed).
        /// Default: the whole project.
        paths: Vec<PathBuf>,
        /// Path to the config file. Paths in it are relative to its directory.
        #[arg(short, long, default_value = "lsdocs.toml")]
        config: PathBuf,
        /// Override `build.source_dir`.
        #[arg(long)]
        source_dir: Option<String>,
        /// Don't reuse or store results in the build cache, plugins' own
        /// included, but not what they downloaded.
        #[arg(long)]
        no_cache: bool,
        /// Apply the safe fixes to the files, then list what is left. Each
        /// pass of fixes builds the project again (up to render), until a
        /// pass changes nothing or after 5 passes; when files changed, one
        /// more build lists what is left.
        #[arg(long)]
        fix: bool,
        /// Output format.
        #[arg(long, value_enum, default_value_t = lint::Format::Text)]
        format: lint::Format,
        /// Exit with 1 when something at this severity or above is listed.
        #[arg(long, value_enum, default_value_t = lint::Level::Warning)]
        level: lint::Level,
    },
    /// List each collection's writers and readers and the shape each
    /// declared; builds nothing.
    Shapes {
        /// Path to the config file. Paths in it are relative to its directory.
        #[arg(short, long, default_value = "lsdocs.toml")]
        config: PathBuf,
        /// Print a `#[derive(Shape)]` type for each distinct shape instead.
        #[arg(long)]
        rust: bool,
        /// The format whose build is meant: some plugins take part in the
        /// build of one only.
        #[arg(long, default_value = "html", value_name = "NAME")]
        format: String,
    },
    /// Build the project as a website, serve it, and rebuild and reload
    /// pages on changes.
    Serve {
        /// Path to the config file. Paths in it are relative to its directory.
        #[arg(short, long, default_value = "lsdocs.toml")]
        config: PathBuf,
        /// Override `build.source_dir`.
        #[arg(long)]
        source_dir: Option<String>,
        /// Override `build.output_dir`.
        #[arg(long)]
        output_dir: Option<String>,
        /// Override `site.base_url`.
        #[arg(long)]
        base_url: Option<String>,
        /// Don't reuse or store results in the build cache, plugins' own
        /// included, but not what they downloaded.
        #[arg(long)]
        no_cache: bool,
        /// Address to listen on.
        #[arg(long, default_value = "127.0.0.1")]
        host: std::net::IpAddr,
        /// Port to listen on (0 picks a free one).
        #[arg(short, long, default_value_t = 8000)]
        port: u16,
    },
    /// Create a starter project: `lsdocs.toml` and `docs/index.md`.
    Init {
        /// Directory to create the project in.
        #[arg(default_value = ".")]
        dir: PathBuf,
    },
    /// Run the language server: LSP over stdio, for the projects (each
    /// `lsdocs.toml`) of the editor's workspace folders.
    Lsp,
    /// List the commands the project's plugins offer, run as
    /// `lsdocs <name> [args...]`.
    #[command(name = "commands")]
    List,
    /// Serve a builtin plugin over stdio (or `LSDOCS_PIPE`), as an
    /// out-of-process plugin. Used for testing.
    #[command(hide = true, name = "plugin-test")]
    PluginTest {
        /// Builtin name, e.g. `parser-myst`.
        name: String,
    },
    /// A command of one of the project's plugins, and its arguments
    /// (untouched).
    #[command(external_subcommand)]
    External(Vec<OsString>),
}

/// What `lsdocs build` builds besides the plain project.
#[derive(Debug, Subcommand)]
enum BuildTarget {
    /// Build one version of the docs into its own folder of the output
    /// folder (`<output>/<VERSION>/`), next to versions built before. Sets
    /// `[project] version` and asks every plugin to build that version;
    /// one must (the `versions` builtin, or a plugin replacing it).
    Version {
        /// The version, e.g. `2.1`: one folder name.
        version: String,
        /// A name that points at this version, e.g. `latest` (repeatable).
        #[arg(long = "alias", value_name = "NAME")]
        aliases: Vec<String>,
        /// Make the site root lead to this version.
        #[arg(long)]
        default: bool,
        /// The version's label for readers (default: the version).
        #[arg(long)]
        title: Option<String>,
    },
}

impl BuildTarget {
    /// The `[project] version` and version request this target sets.
    fn versioning(self) -> (String, Versioning) {
        match self {
            BuildTarget::Version {
                version,
                aliases,
                default,
                title,
            } => (
                version,
                Versioning {
                    aliases: (!aliases.is_empty()).then_some(aliases),
                    default: default.then_some(true),
                    title,
                },
            ),
        }
    }
}

/// The first-party plugins, available as `builtin = "<name>"`.
fn builtins() -> Builtins {
    let builtins = Builtins::new();
    #[cfg(feature = "apidoc-clang")]
    let builtins = builtins.with("apidoc-clang", lsdocs_apidoc_clang::plugin);
    #[cfg(feature = "apidoc-lua")]
    let builtins = builtins.with("apidoc-lua", lsdocs_apidoc_lua::plugin);
    #[cfg(feature = "apidoc-python")]
    let builtins = builtins.with("apidoc-python", lsdocs_apidoc_python::plugin);
    #[cfg(feature = "apidoc-rust")]
    let builtins = builtins.with("apidoc-rust", lsdocs_apidoc_rust::plugin);
    #[cfg(feature = "apidoc-typescript")]
    let builtins = builtins.with("apidoc-typescript", lsdocs_apidoc_typescript::plugin);
    #[cfg(feature = "ext-links")]
    let builtins = builtins.with("ext-links", lsdocs_ext_links::plugin);
    #[cfg(feature = "ext-ref")]
    let builtins = builtins.with("ext-ref", lsdocs_ext_ref::plugin);
    #[cfg(feature = "parser-myst")]
    let builtins = builtins.with("parser-myst", lsdocs_parser_markdown::myst::plugin);
    #[cfg(feature = "parser-pulldown-cmark")]
    let builtins = builtins.with(
        "parser-pulldown-cmark",
        lsdocs_parser_markdown::pulldown_cmark::plugin,
    );
    #[cfg(feature = "parser-rst")]
    let builtins = builtins.with("parser-rst", lsdocs_parser_rst::plugin);
    #[cfg(feature = "sphinx-addons")]
    let builtins = builtins.with("sphinx-addons", lsdocs_sphinx_addons::plugin);
    #[cfg(feature = "extras")]
    let builtins = builtins.with("extras", lsdocs_extras_plugin::plugin);
    #[cfg(feature = "transform-highlight")]
    let builtins = builtins.with("transform-highlight", lsdocs_transform_highlight::plugin);
    #[cfg(feature = "transform-links")]
    let builtins = builtins.with("transform-links", lsdocs_transform_links::plugin);
    #[cfg(feature = "transform-nav")]
    let builtins = builtins.with("transform-nav", lsdocs_transform_nav::plugin);
    #[cfg(feature = "transform-toc")]
    let builtins = builtins.with("transform-toc", lsdocs_transform_toc::plugin);
    #[cfg(feature = "render-html")]
    let builtins = builtins.with("render-html", lsdocs_render_html::plugin);
    #[cfg(feature = "render-latex")]
    let builtins = builtins.with("render-latex", lsdocs_render_latex::plugin);
    #[cfg(feature = "versions")]
    let builtins = builtins.with("versions", lsdocs_versions::plugin);
    builtins
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    log::init(log::Verbosity {
        verbose: cli.verbose,
        quiet: cli.quiet,
        trace_rpc: cli.trace_rpc,
        client_log: matches!(cli.command, Commands::Lsp),
        // A plugin process's stderr is the host's log: only problems.
        default: match cli.command {
            Commands::PluginTest { .. } | Commands::Lsp => "warn",
            // A command's output is the user's: only problems besides it.
            Commands::External(_) | Commands::List => "warn",
            _ => "info",
        },
    });
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("error: failed to start: {e}");
            return ExitCode::FAILURE;
        }
    };
    let result = match cli.command {
        Commands::Build {
            config,
            source_dir,
            output_dir,
            base_url,
            no_cache,
            fail_on_warning: _,
            format,
            graph,
            target,
        } if graph => match target {
            Some(_) => Err("`--graph` cannot be used with `build version`".into()),
            None => match <[String; 1]>::try_from(format) {
                Ok([format]) => runtime.block_on(print_graph(
                    &config,
                    Overrides {
                        source_dir,
                        output_dir,
                        base_url,
                        ..Overrides::default()
                    },
                    &one_format(format, !no_cache),
                )),
                Err(_) => Err("`--graph` prints the hooks of one format: name one".into()),
            },
        },
        Commands::Build {
            config,
            source_dir,
            output_dir,
            base_url,
            no_cache,
            fail_on_warning,
            format,
            graph: _,
            target,
        } => {
            let (version, versioning) = match target.map(BuildTarget::versioning) {
                Some((version, versioning)) => (Some(version), Some(versioning)),
                None => (None, None),
            };
            runtime.block_on(build(
                &config,
                Overrides {
                    source_dir,
                    output_dir,
                    base_url,
                    version,
                },
                versioning,
                &BuildOptions {
                    cache: !no_cache,
                    formats: format,
                    ..BuildOptions::default()
                },
                fail_on_warning,
            ))
        }
        Commands::Lint {
            paths,
            config,
            source_dir,
            no_cache,
            fix,
            format,
            level,
        } => {
            return runtime.block_on(lint::run(lint::Options {
                config,
                overrides: Overrides {
                    source_dir,
                    ..Overrides::default()
                },
                cache: !no_cache,
                paths,
                fix,
                format,
                level,
            }));
        }
        Commands::Shapes {
            config,
            rust,
            format,
        } => runtime.block_on(print_shapes(&config, rust, format)),
        Commands::Serve {
            config,
            source_dir,
            output_dir,
            base_url,
            no_cache,
            host,
            port,
        } => runtime
            .block_on(serve::serve(
                &config,
                &Overrides {
                    source_dir,
                    output_dir,
                    base_url,
                    ..Overrides::default()
                },
                &builtins(),
                &serve::ServeOptions {
                    addr: (host, port).into(),
                    build: BuildOptions {
                        cache: !no_cache,
                        ..BuildOptions::default()
                    },
                },
            ))
            .map(|()| ExitCode::SUCCESS),
        Commands::Init { dir } => init(&dir),
        Commands::PluginTest { name } => runtime.block_on(serve_builtin(&name)),
        Commands::List => return runtime.block_on(commands::list(&cwd())),
        Commands::External(words) => {
            let code = runtime.block_on(commands::run(&cwd(), words));
            // A command's handler may still be reading stdin on a blocking
            // thread: do not wait for it.
            runtime.shutdown_timeout(std::time::Duration::from_secs(1));
            return code;
        }
        Commands::Lsp => {
            let result = runtime.block_on(lsp());
            // Stdin is read on a blocking thread that stays in `read`:
            // dropping the runtime would wait for it forever. The server
            // stopped its sessions already.
            runtime.shutdown_timeout(std::time::Duration::from_secs(1));
            result
        }
    };
    match result {
        Ok(code) => code,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

/// The working directory (`.` if it cannot be read).
fn cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Serves the language server on stdin and stdout until the client exits.
async fn lsp() -> Result<ExitCode, String> {
    lsdocs_lsp::run(tokio::io::stdin(), tokio::io::stdout(), builtins())
        .await
        .map(|()| ExitCode::SUCCESS)
        .map_err(|e| e.to_string())
}

/// Reads the config file, then applies `LSDOCS_*` variables and `cli`.
fn load_config(config_path: &Path, cli: Overrides) -> Result<Config, String> {
    let text = std::fs::read_to_string(config_path)
        .map_err(|e| format!("{}: {e}", config_path.display()))?;
    let mut config =
        Config::from_toml(&text).map_err(|e| format!("{}: {e}", config_path.display()))?;
    config.apply(Overrides::from_env(std::env::vars()));
    config.apply(cli);
    Ok(config)
}

/// The project's root: the directory holding the config file.
fn project_root(config_path: &Path) -> PathBuf {
    match config_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

async fn build(
    config_path: &Path,
    cli: Overrides,
    versioning: Option<Versioning>,
    options: &BuildOptions,
    fail_on_warning: bool,
) -> Result<ExitCode, String> {
    let mut config = load_config(config_path, cli)?;
    if versioning.is_some() {
        config.versioning = versioning;
    }
    let root = project_root(config_path);

    let report = lsdocs_host::build(&config, &root, &builtins(), options)
        .await
        .map_err(|e| e.to_string())?;
    diagnostics::print(&report);
    let cached = match report.cached {
        0 => String::new(),
        n => format!(" ({n} result(s) from the cache)"),
    };
    match &report.formats[..] {
        [] | [_] => eprintln!(
            "built {} document(s) and copied {} asset(s) into {}{cached}",
            report.documents,
            report.assets,
            match report.formats.first() {
                Some(only) => only.output_dir.display().to_string(),
                None => root.join(&config.output_dir).display().to_string(),
            }
        ),
        several => {
            for format in several {
                match &format.error {
                    Some(error) => eprintln!("{}: failed: {error}", format.name),
                    None => eprintln!(
                        "{}: {} document(s), {} file(s) in {}",
                        format.name,
                        format.documents,
                        format.written,
                        format.output_dir.display()
                    ),
                }
            }
            if report.cached > 0 {
                eprintln!("{} result(s) from the cache", report.cached);
            }
        }
    }
    Ok(
        if report.has_errors() || (fail_on_warning && report.has_warnings()) {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        },
    )
}

/// The options to ask about the build of `format`. HTML needs no renderer
/// for that; another name without one is a mistake.
fn one_format(format: String, cache: bool) -> BuildOptions {
    BuildOptions {
        cache,
        output: format != "html",
        formats: vec![format],
    }
}

/// Starts the plugins, prints their collections (see [`shapes`]), and stops
/// them. A shape mismatch fails the start, and so this.
async fn print_shapes(config_path: &Path, rust: bool, format: String) -> Result<ExitCode, String> {
    let config = load_config(config_path, Overrides::default())?;
    let root = project_root(config_path);
    let options = one_format(format, false);
    let session = lsdocs_host::Session::start(config, &root, &builtins(), &options)
        .await
        .map_err(|e| e.to_string())?;
    for plan in session.plans() {
        if rust {
            print!("{}", shapes::rust(&plan.collections));
        } else {
            print!("{}", shapes::list(&plan.collections, plan.graph.plugins()));
        }
    }
    session.stop().await;
    Ok(ExitCode::SUCCESS)
}

/// Starts the plugins, prints the hook graph, and stops them.
async fn print_graph(
    config_path: &Path,
    cli: Overrides,
    options: &BuildOptions,
) -> Result<ExitCode, String> {
    let config = load_config(config_path, cli)?;
    let root = project_root(config_path);
    let session = lsdocs_host::Session::start(config, &root, &builtins(), options)
        .await
        .map_err(|e| e.to_string())?;
    for plan in session.plans() {
        print!("{}", plan.graph.render());
    }
    session.stop().await;
    Ok(ExitCode::SUCCESS)
}

const STARTER_CONFIG: &str = r#"[site]
title = "My Docs"

[[plugins]]
name = "markdown"
builtin = "parser-myst"

[[plugins]]
name = "rst"
builtin = "parser-rst"

[[plugins]]
name = "sphinx"
builtin = "sphinx-addons"

[[plugins]]
name = "extras"
builtin = "extras"

[[plugins]]
name = "toc"
builtin = "transform-toc"

[[plugins]]
name = "links"
builtin = "transform-links"

[[plugins]]
name = "nav"
builtin = "transform-nav"

[[plugins]]
name = "highlight"
builtin = "transform-highlight"

[[plugins]]
name = "html"
builtin = "render-html"
"#;

const STARTER_INDEX: &str = "# Welcome\n\nThis site is built with lsdocs.\n\n## Writing pages\n\nAdd Markdown files under `docs/`.\n\n## Building\n\nRun `lsdocs build` to write the site to `site/`.\n";

fn init(dir: &Path) -> Result<ExitCode, String> {
    let config = dir.join("lsdocs.toml");
    let index = dir.join("docs").join("index.md");
    for path in [&config, &index] {
        if path.exists() {
            return Err(format!("{} already exists", path.display()));
        }
    }
    let write = |path: &Path, text: &str| -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
    };
    write(&config, STARTER_CONFIG)?;
    write(&index, STARTER_INDEX)?;
    let gitignore = dir.join(".gitignore");
    if !gitignore.exists() {
        write(&gitignore, "/site/\n/.lsdocs-cache/\n")?;
    }
    eprintln!("created {} and {}", config.display(), index.display());
    Ok(ExitCode::SUCCESS)
}

async fn serve_builtin(name: &str) -> Result<ExitCode, String> {
    let builtins = builtins();
    let plugin = builtins.make(name).ok_or_else(|| {
        format!(
            "no builtin named `{name}` (available: {})",
            builtins.names().join(", ")
        )
    })?;
    lsdocs_plugin_sdk::serve(plugin)
        .await
        .map_err(|e| e.to_string())?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    #[test]
    #[cfg(all(
        feature = "apidoc-clang",
        feature = "apidoc-lua",
        feature = "apidoc-python",
        feature = "apidoc-rust",
        feature = "apidoc-typescript",
        feature = "ext-links",
        feature = "ext-ref",
        feature = "extras",
        feature = "parser-myst",
        feature = "parser-pulldown-cmark",
        feature = "parser-rst",
        feature = "render-html",
        feature = "render-latex",
        feature = "sphinx-addons",
        feature = "transform-highlight",
        feature = "transform-links",
        feature = "transform-nav",
        feature = "transform-toc",
        feature = "versions",
    ))]
    fn builtins_follow_features() {
        assert_eq!(
            super::builtins().names(),
            [
                "apidoc-clang",
                "apidoc-lua",
                "apidoc-python",
                "apidoc-rust",
                "apidoc-typescript",
                "ext-links",
                "ext-ref",
                "extras",
                "parser-myst",
                "parser-pulldown-cmark",
                "parser-rst",
                "render-html",
                "render-latex",
                "sphinx-addons",
                "transform-highlight",
                "transform-links",
                "transform-nav",
                "transform-toc",
                "versions",
            ]
        );
    }

    #[test]
    fn no_features_no_builtins() {
        #[cfg(not(any(
            feature = "apidoc-clang",
            feature = "apidoc-lua",
            feature = "apidoc-python",
            feature = "apidoc-rust",
            feature = "apidoc-typescript",
            feature = "ext-links",
            feature = "ext-ref",
            feature = "extras",
            feature = "parser-myst",
            feature = "parser-pulldown-cmark",
            feature = "parser-rst",
            feature = "render-html",
            feature = "render-latex",
            feature = "sphinx-addons",
            feature = "transform-highlight",
            feature = "transform-links",
            feature = "transform-nav",
            feature = "transform-toc",
            feature = "versions",
        )))]
        assert!(super::builtins().names().is_empty());
    }
}
