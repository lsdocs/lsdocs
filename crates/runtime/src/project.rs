//! The project the plugins work on: its files, and what they are told
//! about it in `initialize`.

use std::path::{Path, PathBuf};

use lsdocs_config::Config;
use lsdocs_protocol::{
    ConfigInfo, InitializeParams, PROTOCOL_VERSION, ProgramInfo, ProjectInfo, SiteInfo,
};

use crate::PluginError;

/// The `initialize` params for a project with these source files, from
/// the program `host`.
pub fn initialize_params(
    config: &Config,
    root: &Path,
    files: Vec<String>,
    host: ProgramInfo,
) -> InitializeParams {
    InitializeParams {
        protocol_version: PROTOCOL_VERSION.into(),
        host,
        project: ProjectInfo {
            name: config.name.clone(),
            version: config.version.clone(),
            root: std::path::absolute(root)
                .ok()
                .map(|p| p.to_string_lossy().into_owned()),
            source_dir: std::path::absolute(root.join(&config.source_dir))
                .ok()
                .map(|p| p.to_string_lossy().into_owned()),
            files,
            output_dir: std::path::absolute(root.join(&config.output_dir))
                .ok()
                .map(|p| p.to_string_lossy().into_owned()),
            versioning: config
                .versioning
                .as_ref()
                .map(|v| lsdocs_protocol::VersionRequest {
                    aliases: v.aliases.clone(),
                    default: v.default,
                    title: v.title.clone(),
                }),
        },
        site: SiteInfo {
            title: config.title.clone(),
            base_url: config.base_url.clone(),
        },
        config: ConfigInfo {
            dir: std::path::absolute(config_dir(root))
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            name: String::new(),
        },
        // The host sets the stash root; each plugin gets a directory in it.
        stash: String::new(),
    }
}

/// Where plugins' settings are: `.config/` in the project directory.
pub fn config_dir(root: &Path) -> PathBuf {
    root.join(".config")
}

/// Files under `dir`, relative to it with `/` separators, sorted. Hidden
/// files and directories (starting with `.`) are skipped.
pub fn discover(dir: &Path) -> Result<Vec<String>, PluginError> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) -> Result<(), PluginError> {
        let entries = std::fs::read_dir(dir).map_err(|e| PluginError::io(dir, e))?;
        for entry in entries {
            let entry = entry.map_err(|e| PluginError::io(dir, e))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let file_type = entry
                .file_type()
                .map_err(|e| PluginError::io(entry.path(), e))?;
            if file_type.is_dir() {
                walk(&entry.path(), &rel, out)?;
            } else {
                out.push(rel);
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(dir, "", &mut files)?;
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn plugins_are_told_the_project_name_and_version() {
        let config = Config::from_toml(
            "[project]
name = \"My Project\"
version = \"2.1\"
",
        )
        .unwrap();
        let params = initialize_params(
            &config,
            Path::new("proj"),
            Vec::new(),
            ProgramInfo::default(),
        );
        assert_eq!(params.project.name.as_deref(), Some("My Project"));
        assert_eq!(params.project.version.as_deref(), Some("2.1"));
    }

    #[test]
    fn plugins_are_told_the_output_dir_and_version_request() {
        let mut config = Config::from_toml("[build]\noutput_dir = \"public\"\n").unwrap();
        let params = initialize_params(
            &config,
            Path::new("proj"),
            Vec::new(),
            ProgramInfo::default(),
        );
        let out = params.project.output_dir.unwrap();
        assert!(Path::new(&out).is_absolute(), "{out}");
        assert!(out.ends_with("public"), "{out}");
        assert_eq!(params.project.versioning, None);
        config.versioning = Some(lsdocs_config::Versioning {
            aliases: Some(vec!["latest".into()]),
            default: None,
            title: Some("Two".into()),
        });
        let params = initialize_params(
            &config,
            Path::new("proj"),
            Vec::new(),
            ProgramInfo::default(),
        );
        assert_eq!(
            params.project.versioning,
            Some(lsdocs_protocol::VersionRequest {
                aliases: Some(vec!["latest".into()]),
                default: None,
                title: Some("Two".into()),
            })
        );
    }
}
