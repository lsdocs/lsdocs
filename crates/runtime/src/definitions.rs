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
    /// Debug lines: which override won where every definition is an
    /// override of a node kind. Node kinds carry no attributes, so such
    /// overrides (shared kinds like apidoc's `custom:api-item`) are by
    /// design and change nothing.
    pub quiet_notes: Vec<String>,
    /// Warnings: project `overrides` entries naming something the plugin
    /// does not define.
    pub unmatched: Vec<String>,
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
        if first == second {
            return write!(
                f,
                "{kind} `{name}` is defined twice by `{first}`; mark one \
                 definition as an override"
            );
        }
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
    /// Position in declaration order over all plugins.
    seq: usize,
    is_override: bool,
    value: T,
}

/// Collects the definitions of one kind, by name, in config order.
struct Collector<T> {
    kind: &'static str,
    by_name: BTreeMap<String, Vec<Candidate<T>>>,
    next: usize,
}

impl<T> Collector<T> {
    fn new(kind: &'static str) -> Self {
        Self {
            kind,
            by_name: BTreeMap::new(),
            next: 0,
        }
    }

    fn add(&mut self, name: &str, owner: usize, is_override: bool, value: T) {
        let candidate = Candidate {
            owner,
            seq: self.next,
            is_override,
            value,
        };
        self.next += 1;
        self.by_name
            .entry(name.to_owned())
            .or_default()
            .push(candidate);
    }

    /// Picks one definition per name. Returns the winners in declaration
    /// order (config order of the plugin, then the order it listed them),
    /// with the owner's index.
    fn pick(
        self,
        owners: &[String],
        notes: &mut Vec<String>,
        quiet_notes: &mut Vec<String>,
    ) -> Result<Vec<(usize, String, T)>, DefinitionError> {
        let mut picked: Vec<(usize, usize, String, T)> = Vec::new();
        for (name, mut candidates) in self.by_name {
            let winner = match candidates.iter().rposition(|c| c.is_override) {
                Some(at) => {
                    if candidates.len() > 1 {
                        let quiet = self.kind == "node" && candidates.iter().all(|c| c.is_override);
                        let to = if quiet {
                            &mut *quiet_notes
                        } else {
                            &mut *notes
                        };
                        to.push(format!(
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
            picked.push((winner.seq, winner.owner, name, winner.value));
        }
        picked.sort_by_key(|(seq, ..)| *seq);
        Ok(picked
            .into_iter()
            .map(|(_, owner, name, value)| (owner, name, value))
            .collect())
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
        nodes.add(kind.name(), 0, false, ());
    }
    let mut directives: Collector<DirectiveSyntax> = Collector::new("directive");
    let mut roles: Collector<RoleSyntax> = Collector::new("role");
    let mut unmatched = Vec::new();

    for (i, definer) in definers.iter().enumerate() {
        let owner = i + 1;
        let marked = |wanted: &DefinitionRef| definer.overrides.contains(wanted);
        for node in &definer.defines.nodes {
            let by_project = marked(&DefinitionRef::Node(node.name.clone()));
            nodes.add(&node.name, owner, node.is_override || by_project, ());
        }
        for directive in &definer.defines.directives {
            let name = &directive.syntax.name;
            let by_project = marked(&DefinitionRef::Directive(name.clone()));
            let value = directive.syntax.clone();
            directives.add(name, owner, directive.is_override || by_project, value);
        }
        for role in &definer.defines.roles {
            let name = &role.syntax.name;
            let by_project = marked(&DefinitionRef::Role(name.clone()));
            let value = role.syntax.clone();
            roles.add(name, owner, role.is_override || by_project, value);
        }
        for reference in definer.overrides {
            let (kind, name, defined) = match reference {
                DefinitionRef::Node(n) => (
                    "node",
                    n,
                    definer.defines.nodes.iter().any(|d| d.name == *n),
                ),
                DefinitionRef::Directive(n) => (
                    "directive",
                    n,
                    definer
                        .defines
                        .directives
                        .iter()
                        .any(|d| d.syntax.name == *n),
                ),
                DefinitionRef::Role(n) => (
                    "role",
                    n,
                    definer.defines.roles.iter().any(|d| d.syntax.name == *n),
                ),
            };
            if !defined {
                unmatched.push(format!(
                    "plugin `{}` overrides {kind} `{name}`, which it does not define",
                    definer.config_name
                ));
            }
        }
    }

    let mut notes = Vec::new();
    let mut quiet_notes = Vec::new();
    let node_owners = nodes
        .pick(&owners, &mut notes, &mut quiet_notes)?
        .into_iter()
        .map(|(owner, name, ())| (name, owners[owner].clone()))
        .collect();
    let directives = directives.pick(&owners, &mut notes, &mut quiet_notes)?;
    let roles = roles.pick(&owners, &mut notes, &mut quiet_notes)?;
    Ok(Resolved {
        syntax: Syntax {
            directives: directives.into_iter().map(|(_, _, d)| d).collect(),
            roles: roles.into_iter().map(|(_, _, r)| r).collect(),
        },
        node_owners,
        notes,
        quiet_notes,
        unmatched,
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
    fn shared_node_overrides_are_noted_quietly() {
        let a = defines_node("custom:api-item", true);
        let b = defines_node("custom:api-item", true);
        let resolved = resolve(&[definer("py", &a, &[]), definer("ts", &b, &[])]).unwrap();
        assert!(resolved.notes.is_empty(), "{:?}", resolved.notes);
        assert_eq!(resolved.quiet_notes.len(), 1);
        assert!(resolved.quiet_notes[0].contains("ts"));
        // Overriding a core kind is still worth an info line.
        let core = defines_node("admonition", true);
        let resolved = resolve(&[definer("mine", &core, &[])]).unwrap();
        assert_eq!(resolved.notes.len(), 1, "{:?}", resolved.notes);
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

    #[test]
    fn declaration_order_is_kept_within_a_plugin() {
        let a = Defines {
            directives: vec![directive("zeta", false), directive("alpha", false)],
            ..Defines::default()
        };
        let b = defines_directive("beta", false);
        let resolved = resolve(&[definer("a", &a, &[]), definer("b", &b, &[])]).unwrap();
        let names: Vec<_> = resolved
            .syntax
            .directives
            .iter()
            .map(|d| d.name.as_str())
            .collect();
        assert_eq!(names, ["zeta", "alpha", "beta"]);
    }

    #[test]
    fn twice_by_one_plugin_says_so() {
        let a = Defines {
            directives: vec![directive("note", false), directive("note", false)],
            ..Defines::default()
        };
        let message = resolve(&[definer("mine", &a, &[])])
            .unwrap_err()
            .to_string();
        assert!(message.contains("twice by `mine`"), "{message}");
        assert!(!message.contains("both"), "{message}");
    }

    #[test]
    fn unmatched_project_override_is_reported() {
        let a = defines_directive("note", false);
        let mine = [DefinitionRef::Role("ref".into())];
        let resolved = resolve(&[definer("mine", &a, &mine)]).unwrap();
        assert_eq!(resolved.unmatched.len(), 1);
        assert!(resolved.unmatched[0].contains("mine") && resolved.unmatched[0].contains("ref"));
    }
}
