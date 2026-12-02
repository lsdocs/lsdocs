//! Why starting, talking to or stopping a plugin failed.

use std::fmt;
use std::path::PathBuf;

/// A plugin could not be started, failed a request, or the project's files
/// could not be listed for it.
#[derive(Debug)]
pub enum PluginError {
    /// The configuration cannot be used as written.
    Config(String),
    /// Reading a file or directory failed.
    Io {
        /// The file or directory involved.
        path: PathBuf,
        /// What went wrong.
        error: std::io::Error,
    },
    /// A plugin names a builtin that does not exist.
    UnknownBuiltin {
        /// Plugin name from the config.
        plugin: String,
        /// The builtin it asked for.
        builtin: String,
        /// Builtins that do exist.
        known: String,
    },
    /// A plugin process could not be started or waited on.
    Launch {
        /// Plugin name from the config.
        plugin: String,
        /// What went wrong.
        error: std::io::Error,
    },
    /// A plugin started but did not complete the handshake.
    Handshake {
        /// Plugin name from the config.
        plugin: String,
        /// What went wrong.
        message: String,
    },
    /// A plugin speaks a different protocol version.
    ProtocolMismatch {
        /// Plugin name from the config.
        plugin: String,
        /// The plugin's version.
        theirs: String,
        /// The host's version.
        ours: String,
    },
    /// A plugin request failed.
    Request {
        /// Plugin name from the config.
        plugin: String,
        /// The phase, e.g. `"parse"`.
        phase: String,
        /// The source file being processed.
        source_file: String,
        /// What went wrong.
        message: String,
    },
    /// A plugin's process exited while a request to it was in flight.
    Died {
        /// Plugin name from the config.
        plugin: String,
        /// The phase, e.g. `"parse"`.
        phase: String,
        /// The source file being processed.
        source_file: String,
        /// How it exited, if that was known in time.
        status: Option<std::process::ExitStatus>,
    },
}

impl PluginError {
    pub(crate) fn io(path: impl Into<PathBuf>, error: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            error,
        }
    }

    pub(crate) fn launch(plugin: &str, error: std::io::Error) -> Self {
        Self::Launch {
            plugin: plugin.into(),
            error,
        }
    }

    pub(crate) fn handshake(plugin: &str, message: impl Into<String>) -> Self {
        Self::Handshake {
            plugin: plugin.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PluginError::Config(msg) => write!(f, "config: {msg}"),
            PluginError::Io { path, error } => write!(f, "{}: {error}", path.display()),
            PluginError::UnknownBuiltin {
                plugin,
                builtin,
                known,
            } => write!(
                f,
                "plugin `{plugin}`: no builtin named `{builtin}` (available: {known})"
            ),
            PluginError::Launch { plugin, error } => {
                write!(f, "plugin `{plugin}`: failed to launch: {error}")
            }
            PluginError::Handshake { plugin, message } => {
                write!(f, "plugin `{plugin}`: {message}")
            }
            PluginError::ProtocolMismatch {
                plugin,
                theirs,
                ours,
            } => write!(
                f,
                "plugin `{plugin}` speaks protocol version {theirs}, but this lsdocs speaks {ours}"
            ),
            PluginError::Request {
                plugin,
                phase,
                source_file,
                message,
            } => write!(
                f,
                "plugin `{plugin}` failed to {phase} {source_file}: {message}"
            ),
            PluginError::Died {
                plugin,
                phase,
                source_file,
                status: Some(status),
            } => match status.code() {
                // The same words on every platform (Windows' own says
                // "exit code"); a Unix signal keeps the standard text.
                Some(code) => write!(
                    f,
                    "plugin `{plugin}` exited (exit status: {code}) during {phase} of {source_file}"
                ),
                None => write!(
                    f,
                    "plugin `{plugin}` exited ({status}) during {phase} of {source_file}"
                ),
            },
            PluginError::Died {
                plugin,
                phase,
                source_file,
                status: None,
            } => write!(
                f,
                "plugin `{plugin}` exited during {phase} of {source_file}"
            ),
        }
    }
}

impl std::error::Error for PluginError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            PluginError::Io { error, .. } | PluginError::Launch { error, .. } => Some(error),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An exit status with code `code`.
    fn exited(code: u8) -> std::process::ExitStatus {
        #[cfg(unix)]
        let status = std::os::unix::process::ExitStatusExt::from_raw(i32::from(code) << 8);
        #[cfg(windows)]
        let status = std::os::windows::process::ExitStatusExt::from_raw(u32::from(code));
        status
    }

    #[test]
    fn died_says_exit_status_on_every_platform() {
        let error = PluginError::Died {
            plugin: "txt".into(),
            phase: "parse".into(),
            source_file: "index.txt".into(),
            status: Some(exited(3)),
        };
        assert_eq!(
            error.to_string(),
            "plugin `txt` exited (exit status: 3) during parse of index.txt"
        );
    }
}
