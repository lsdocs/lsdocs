//! Resolving what plugins define.
//!
//! Every plugin declares node kinds, directives and roles. [`resolve`]
//! merges them: a name defined twice is an error unless one of the
//! definitions is an override (see "Definitions and overrides" in the wire
//! spec).

use std::collections::BTreeMap;
use std::fmt;

use lsdocs_config::DefinitionRef;
use lsdocs_plugin_sdk::hooks::Kind;
use lsdocs_protocol::{Defines, DirectiveSyntax, RoleSyntax, Syntax};

/// The owner name of core node kinds.
const CORE: &str = "lsdocs";

/// What one configured plugin defines.
#[derive(Debug, Clone, Copy)]
pub struct Definer<'a> {
    /// The plugin's name in the project configuration.
    pub config_name: &'a str,
    /// What the plugin declared.
    pub defines: &'a Defines,
    /// What the project marks as overrides for this plugin.
    pub overrides: &'a [DefinitionRef],
}

/// The merged definitions.
#[derive(Debug, Clone, Default)]
pub struct Resolved {
    /// The directives and roles parsers are given.
    pub syntax: Syntax,
    /// Node kind -> config name of its owner (`"lsdocs"` for core kinds).
    pub node_owners: BTreeMap<String, String>,
    /// Info lines: which override won.
    pub notes: Vec<String>,
}

/// Why definitions could not be merged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefinitionError {
    /// Two plugins define one name and neither overrides.
    Duplicate {
        /// `"node"`, `"directive"` or `"role"`.
        kind: &'static str,
        /// The name defined twice.
        name: String,
        /// Config name of the first definer (`"lsdocs"` for core nodes).
        first: String,
        /// Config name of the second definer.
        second: String,
    },
}

impl fmt::Display for DefinitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self::Duplicate {
            kind,
            name,
            first,
            second,
        } = self;
        write!(
            f,
            "{kind} `{name}` is defined by both `{first}` and `{second}`; \
             mark one definition as an override (`overrides` in the plugin's \
             `[[plugins]]` entry)"
        )
    }
}

impl std::error::Error for DefinitionError {}

/// One definition of a name.
struct Candidate<T> {
    owner: usize,
    is_override: bool,
    value: T,
}

/// Collects the definitions of one kind, by name, in config order.
struct Collector<T> {
    kind: &'static str,
    by_name: BTreeMap<String, Vec<Candidate<T>>>,
}

impl<T> Collector<T> {
    fn new(kind: &'static str) -> Self {
        Self {
            kind,
            by_name: BTreeMap::new(),
        }
    }

    fn add(&mut self, name: &str, candidate: Candidate<T>) {
        self.by_name
            .entry(name.to_owned())
            .or_default()
            .push(candidate);
    }

    /// Picks one definition per name. Returns the winners in config order
    /// (then declaration order), with the owner's index.
    fn pick(
        self,
        owners: &[String],
        notes: &mut Vec<String>,
    ) -> Result<Vec<(usize, String, T)>, DefinitionError> {
        let mut picked = Vec::new();
        for (name, mut candidates) in self.by_name {
            let winner = match candidates.iter().rposition(|c| c.is_override) {
                Some(at) => {
                    if candidates.len() > 1 {
                        notes.push(format!(
                            "{} `{name}`: the override from `{}` wins",
                            self.kind, owners[candidates[at].owner]
                        ));
                    }
                    candidates.swap_remove(at)
                }
                None if candidates.len() > 1 => {
                    return Err(DefinitionError::Duplicate {
                        kind: self.kind,
                        first: owners[candidates[0].owner].clone(),
                        second: owners[candidates[1].owner].clone(),
                        name,
                    });
                }
                None => candidates.swap_remove(0),
            };
            picked.push((winner.owner, name, winner.value));
        }
        Ok(picked)
    }
}

/// Merges what every plugin defines, given in config order.
///
/// # Errors
///
/// [`DefinitionError::Duplicate`] when two definitions of one name clash and
/// none is an override. Among overrides the last wins, and `notes` says so.
pub fn resolve(definers: &[Definer]) -> Result<Resolved, DefinitionError> {
    // Index 0 is the host, which owns the core node kinds.
    let mut owners = vec![CORE.to_owned()];
    owners.extend(definers.iter().map(|d| d.config_name.to_owned()));

    let mut nodes = Collector::new("node");
    for kind in Kind::ALL {
        nodes.add(
            kind.name(),
            Candidate {
                owner: 0,
                is_override: false,
                value: (),
            },
        );
    }
    let mut directives: Collector<DirectiveSyntax> = Collector::new("directive");
    let mut roles: Collector<RoleSyntax> = Collector::new("role");

    for (i, definer) in definers.iter().enumerate() {
        let owner = i + 1;
        let named = |reference: fn(&DefinitionRef) -> Option<&str>, name: &str| {
            definer.overrides.iter().any(|r| reference(r) == Some(name))
        };
        for node in &definer.defines.nodes {
            nodes.add(
                &node.name,
                Candidate {
                    owner,
                    is_override: node.is_override
                        || named(
                            |r| match r {
                                DefinitionRef::Node(n) => Some(n),
                                _ => None,
                            },
                            &node.name,
                        ),
                    value: (),
                },
            );
        }
        for directive in &definer.defines.directives {
            directives.add(
                &directive.syntax.name,
                Candidate {
                    owner,
                    is_override: directive.is_override
                        || named(
                            |r| match r {
                                DefinitionRef::Directive(n) => Some(n),
                                _ => None,
                            },
                            &directive.syntax.name,
                        ),
                    value: directive.syntax.clone(),
                },
            );
        }
        for role in &definer.defines.roles {
            roles.add(
                &role.syntax.name,
                Candidate {
                    owner,
                    is_override: role.is_override
                        || named(
                            |r| match r {
                                DefinitionRef::Role(n) => Some(n),
                                _ => None,
                            },
                            &role.syntax.name,
                        ),
                    value: role.syntax.clone(),
                },
            );
        }
    }

    let mut notes = Vec::new();
    let node_owners = nodes
        .pick(&owners, &mut notes)?
        .into_iter()
        .map(|(owner, name, ())| (name, owners[owner].clone()))
        .collect();
    let mut directives = directives.pick(&owners, &mut notes)?;
    let mut roles = roles.pick(&owners, &mut notes)?;
    // Config order of the owner; stable, so names stay sorted within one.
    directives.sort_by_key(|(owner, _, _)| *owner);
    roles.sort_by_key(|(owner, _, _)| *owner);
    Ok(Resolved {
        syntax: Syntax {
            directives: directives.into_iter().map(|(_, _, d)| d).collect(),
            roles: roles.into_iter().map(|(_, _, r)| r).collect(),
        },
        node_owners,
        notes,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use lsdocs_config::DefinitionRef;
    use lsdocs_protocol::{Defines, Definition, DirectiveSyntax, NodeDefinition, RoleSyntax};

    use super::*;

    fn directive(name: &str, is_override: bool) -> Definition<DirectiveSyntax> {
        Definition {
            syntax: DirectiveSyntax {
                name: name.into(),
                ..DirectiveSyntax::default()
            },
            is_override,
        }
    }

    fn role(name: &str) -> Definition<RoleSyntax> {
        Definition {
            syntax: RoleSyntax { name: name.into() },
            is_override: false,
        }
    }

    fn defines_directive(name: &str, is_override: bool) -> Defines {
        Defines {
            directives: vec![directive(name, is_override)],
            ..Defines::default()
        }
    }

    fn defines_node(name: &str, is_override: bool) -> Defines {
        Defines {
            nodes: vec![NodeDefinition {
                name: name.into(),
                is_override,
            }],
            ..Defines::default()
        }
    }

    fn definer<'a>(
        name: &'a str,
        defines: &'a Defines,
        overrides: &'a [DefinitionRef],
    ) -> Definer<'a> {
        Definer {
            config_name: name,
            defines,
            overrides,
        }
    }

    #[test]
    fn duplicate_directive_is_an_error() {
        let (a, b) = (
            defines_directive("note", false),
            defines_directive("note", false),
        );
        let err = resolve(&[definer("first", &a, &[]), definer("second", &b, &[])]).unwrap_err();
        let DefinitionError::Duplicate {
            kind,
            name,
            first,
            second,
        } = &err;
        assert_eq!(
            (*kind, name.as_str(), first.as_str(), second.as_str()),
            ("directive", "note", "first", "second")
        );
        let message = err.to_string();
        assert!(
            message.contains("first") && message.contains("second"),
            "{message}"
        );
    }

    #[test]
    fn override_flag_wins() {
        let (a, b) = (
            defines_directive("note", false),
            defines_directive("note", true),
        );
        let resolved = resolve(&[definer("first", &a, &[]), definer("second", &b, &[])]).unwrap();
        assert_eq!(resolved.syntax.directives.len(), 1);
        let other = resolve(&[definer("first", &b, &[]), definer("second", &a, &[])]).unwrap();
        assert_eq!(other.syntax.directives.len(), 1);
    }

    #[test]
    fn project_override_wins() {
        let (a, b) = (
            defines_directive("note", false),
            defines_directive("note", false),
        );
        let mine = [DefinitionRef::Directive("note".into())];
        let resolved = resolve(&[definer("first", &a, &[]), definer("second", &b, &mine)]).unwrap();
        assert_eq!(resolved.syntax.directives.len(), 1);
    }

    #[test]
    fn last_override_wins() {
        let mut a = defines_directive("note", false);
        a.directives[0].syntax.required_arguments = 1;
        let mut b = defines_directive("note", true);
        b.directives[0].syntax.required_arguments = 2;
        let mut c = defines_directive("note", true);
        c.directives[0].syntax.required_arguments = 3;
        let resolved = resolve(&[
            definer("one", &a, &[]),
            definer("two", &b, &[]),
            definer("three", &c, &[]),
        ])
        .unwrap();
        assert_eq!(resolved.syntax.directives.len(), 1);
        assert_eq!(resolved.syntax.directives[0].required_arguments, 3);
        assert!(
            resolved
                .notes
                .iter()
                .any(|n| n.contains("three") && n.contains("note")),
            "{:?}",
            resolved.notes
        );
    }

    #[test]
    fn redefining_a_core_node_needs_override() {
        let plain = defines_node("admonition", false);
        let err = resolve(&[definer("mine", &plain, &[])]).unwrap_err();
        let DefinitionError::Duplicate {
            kind,
            first,
            second,
            ..
        } = &err;
        assert_eq!(
            (*kind, first.as_str(), second.as_str()),
            ("node", "lsdocs", "mine")
        );

        let flagged = defines_node("admonition", true);
        let resolved = resolve(&[definer("mine", &flagged, &[])]).unwrap();
        assert_eq!(resolved.node_owners["admonition"], "mine");

        let by_project = [DefinitionRef::Node("admonition".into())];
        resolve(&[definer("mine", &plain, &by_project)]).unwrap();
    }

    #[test]
    fn custom_node_owners_are_recorded() {
        let a = defines_node("custom:x", false);
        let resolved = resolve(&[definer("mine", &a, &[])]).unwrap();
        assert_eq!(resolved.node_owners["custom:x"], "mine");
        assert_eq!(resolved.node_owners["paragraph"], "lsdocs");
    }

    #[test]
    fn role_name_beats_pattern() {
        let a = Defines {
            roles: vec![role("py:func")],
            ..Defines::default()
        };
        let b = Defines {
            roles: vec![role("py:*")],
            ..Defines::default()
        };
        let resolved = resolve(&[definer("a", &a, &[]), definer("b", &b, &[])]).unwrap();
        let names: Vec<_> = resolved
            .syntax
            .roles
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(names, ["py:func", "py:*"]);
    }

    #[test]
    fn two_patterns_for_one_domain_clash() {
        let a = Defines {
            roles: vec![role("py:*")],
            ..Defines::default()
        };
        let b = Defines {
            roles: vec![role("py:*")],
            ..Defines::default()
        };
        let err = resolve(&[definer("a", &a, &[]), definer("b", &b, &[])]).unwrap_err();
        assert!(matches!(
            err,
            DefinitionError::Duplicate { kind: "role", .. }
        ));
    }
}
