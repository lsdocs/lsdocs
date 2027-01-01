//! Resolving what plugins define.
//!
//! Parsers build in directives and roles; every plugin declares node
//! kinds, directives and roles. [`resolve`] settles each name as "Definitions
//! and overrides" in the wire spec says: built-ins are the base, plugin
//! definitions apply in config order, and redefining an earlier name takes an
//! override.

use std::collections::BTreeMap;
use std::fmt;

use lsdocs_config::DefinitionRef;
use lsdocs_plugin_sdk::hooks::Kind;
use lsdocs_protocol::{Builtins, Defines, DirectiveSyntax, RoleSyntax, Syntax};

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
    /// What the plugin's format builds in, if it is a parser.
    pub builtins: Option<&'a Builtins>,
}

/// Where a definition came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// Built into these parsers (config names, in config order).
    Builtin {
        /// The parsers building the name in.
        parsers: Vec<String>,
    },
    /// Defined by a plugin (its config name; `"lsdocs"` for core nodes).
    Plugin(String),
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Builtin { parsers } => write!(f, "{} built-in", parsers.join(", ")),
            Self::Plugin(name) => f.write_str(name),
        }
    }
}

/// One override that replaced an earlier definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replacement {
    /// `"node"`, `"directive"` or `"role"`.
    pub kind: &'static str,
    /// The name redefined.
    pub name: String,
    /// Config name of the overriding plugin.
    pub by: String,
    /// The definition it replaced.
    pub replaced: Origin,
}

impl fmt::Display for Replacement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} overrides `{}` ({})",
            self.by, self.name, self.replaced
        )
    }
}

/// The merged definitions.
#[derive(Debug, Clone, Default)]
pub struct Resolved {
    /// The directives and roles plugins define, which parsers are given.
    /// A built-in no plugin overrides is not among them.
    pub syntax: Syntax,
    /// Node kind -> config name of its owner (`"lsdocs"` for core kinds).
    pub node_owners: BTreeMap<String, String>,
    /// Every replacement, in config order; the host logs each at `info`.
    pub replaced: Vec<Replacement>,
    /// Warnings: project `overrides` entries naming something the plugin
    /// does not define.
    pub unmatched: Vec<String>,
}

/// Why definitions could not be merged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefinitionError {
    /// A plugin redefines an earlier name without an override.
    Redefined {
        /// The name defined twice.
        name: String,
        /// `"node"`, `"directive"` or `"role"`.
        kind: &'static str,
        /// The earlier definition.
        earlier: Origin,
        /// Config name of the plugin redefining it.
        later: String,
    },
}

impl fmt::Display for DefinitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self::Redefined {
            name,
            kind,
            earlier,
            later,
        } = self;
        if *earlier == Origin::Plugin(later.clone()) {
            return write!(
                f,
                "{kind} `{name}` is defined twice by `{later}`; mark one \
                 definition as an override"
            );
        }
        let earlier = match earlier {
            Origin::Plugin(name) => format!("`{name}`"),
            builtin @ Origin::Builtin { .. } => builtin.to_string(),
        };
        write!(
            f,
            "{kind} `{name}` is defined by both {earlier} and `{later}`; mark \
             `{later}`'s definition as an override (`override` in its \
             definition, or `overrides` in its `[[plugins]]` entry)"
        )
    }
}

impl std::error::Error for DefinitionError {}

/// The current definition of a name.
struct Current<T> {
    origin: Origin,
    /// Declaration order over all plugins, for plugin definitions.
    seq: Option<usize>,
    value: Option<T>,
}

/// Settles the definitions of one kind, by name.
struct Layer<T> {
    kind: &'static str,
    by_name: BTreeMap<String, Current<T>>,
    next: usize,
}

impl<T> Layer<T> {
    fn new(kind: &'static str) -> Self {
        Self {
            kind,
            by_name: BTreeMap::new(),
            next: 0,
        }
    }

    /// Adds a base definition (a built-in or a core node).
    fn base(&mut self, name: &str, origin: Origin) {
        match self.by_name.get_mut(name) {
            Some(Current {
                origin: Origin::Builtin { parsers },
                ..
            }) => {
                if let Origin::Builtin { parsers: more } = origin {
                    parsers.extend(more);
                }
            }
            _ => {
                self.by_name.insert(
                    name.to_owned(),
                    Current {
                        origin,
                        seq: None,
                        value: None,
                    },
                );
            }
        }
    }

    /// Adds a plugin definition, in config order.
    fn define(
        &mut self,
        name: &str,
        by: &str,
        is_override: bool,
        value: T,
        replaced: &mut Vec<Replacement>,
    ) -> Result<(), DefinitionError> {
        let seq = self.next;
        self.next += 1;
        let current = Current {
            origin: Origin::Plugin(by.to_owned()),
            seq: Some(seq),
            value: Some(value),
        };
        if let Some(earlier) = self.by_name.insert(name.to_owned(), current) {
            if !is_override {
                return Err(DefinitionError::Redefined {
                    name: name.to_owned(),
                    kind: self.kind,
                    earlier: earlier.origin,
                    later: by.to_owned(),
                });
            }
            replaced.push(Replacement {
                kind: self.kind,
                name: name.to_owned(),
                by: by.to_owned(),
                replaced: earlier.origin,
            });
        }
        Ok(())
    }

    /// Every name with its owner.
    fn owners(&self) -> BTreeMap<String, String> {
        self.by_name
            .iter()
            .map(|(name, current)| {
                let owner = match &current.origin {
                    Origin::Plugin(p) => p.clone(),
                    Origin::Builtin { parsers } => parsers.join(", "),
                };
                (name.clone(), owner)
            })
            .collect()
    }

    /// The plugin definitions that won, in declaration order.
    fn winners(self) -> Vec<T> {
        let mut won: Vec<_> = self
            .by_name
            .into_values()
            .filter_map(|c| Some((c.seq?, c.value?)))
            .collect();
        won.sort_by_key(|(seq, _)| *seq);
        won.into_iter().map(|(_, value)| value).collect()
    }
}

/// Merges what every plugin defines, given in config order.
///
/// # Errors
///
/// [`DefinitionError::Redefined`] when a plugin redefines a built-in, a core
/// node or an earlier plugin's definition without an override.
pub fn resolve(definers: &[Definer]) -> Result<Resolved, DefinitionError> {
    let mut nodes: Layer<()> = Layer::new("node");
    for kind in Kind::ALL {
        nodes.base(kind.name(), Origin::Plugin(CORE.to_owned()));
    }
    let mut directives: Layer<DirectiveSyntax> = Layer::new("directive");
    let mut roles: Layer<RoleSyntax> = Layer::new("role");
    for definer in definers {
        let Some(builtins) = definer.builtins else {
            continue;
        };
        let origin = || Origin::Builtin {
            parsers: vec![definer.config_name.to_owned()],
        };
        for directive in &builtins.directives {
            directives.base(&directive.name, origin());
        }
        for role in &builtins.roles {
            roles.base(&role.name, origin());
        }
    }

    let mut replaced = Vec::new();
    let mut unmatched = Vec::new();
    for definer in definers {
        let by = definer.config_name;
        let marked = |wanted: &DefinitionRef| definer.overrides.contains(wanted);
        for node in &definer.defines.nodes {
            let forced = marked(&DefinitionRef::Node(node.name.clone()));
            nodes.define(
                &node.name,
                by,
                node.is_override || forced,
                (),
                &mut replaced,
            )?;
        }
        for directive in &definer.defines.directives {
            let name = &directive.syntax.name;
            let forced = marked(&DefinitionRef::Directive(name.clone()));
            let value = directive.syntax.clone();
            directives.define(
                name,
                by,
                directive.is_override || forced,
                value,
                &mut replaced,
            )?;
        }
        for role in &definer.defines.roles {
            let name = &role.syntax.name;
            let forced = marked(&DefinitionRef::Role(name.clone()));
            let value = role.syntax.clone();
            roles.define(name, by, role.is_override || forced, value, &mut replaced)?;
        }
        for reference in definer.overrides {
            let defines = definer.defines;
            let (kind, name, defined) = match reference {
                DefinitionRef::Node(n) => ("node", n, defines.nodes.iter().any(|d| d.name == *n)),
                DefinitionRef::Directive(n) => (
                    "directive",
                    n,
                    defines.directives.iter().any(|d| d.syntax.name == *n),
                ),
                DefinitionRef::Role(n) => {
                    ("role", n, defines.roles.iter().any(|d| d.syntax.name == *n))
                }
            };
            if !defined {
                unmatched.push(format!(
                    "plugin `{by}` overrides {kind} `{name}`, which it does not define"
                ));
            }
        }
    }

    Ok(Resolved {
        node_owners: nodes.owners(),
        syntax: Syntax {
            directives: directives.winners(),
            roles: roles.winners(),
        },
        replaced,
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
            syntax: RoleSyntax {
                name: name.into(),
                ..RoleSyntax::default()
            },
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
                draws: Vec::new(),
            }],
            ..Defines::default()
        }
    }

    fn builtins(directives: &[&str], roles: &[&str]) -> Builtins {
        Builtins {
            directives: directives
                .iter()
                .map(|&name| DirectiveSyntax {
                    name: name.into(),
                    ..DirectiveSyntax::default()
                })
                .collect(),
            roles: roles
                .iter()
                .map(|&name| RoleSyntax {
                    name: name.into(),
                    ..RoleSyntax::default()
                })
                .collect(),
        }
    }

    static NOTHING: Defines = Defines {
        nodes: Vec::new(),
        directives: Vec::new(),
        roles: Vec::new(),
    };

    fn definer<'a>(
        name: &'a str,
        defines: &'a Defines,
        overrides: &'a [DefinitionRef],
    ) -> Definer<'a> {
        Definer {
            config_name: name,
            defines,
            overrides,
            builtins: None,
        }
    }

    fn parser<'a>(name: &'a str, builtins: &'a Builtins) -> Definer<'a> {
        Definer {
            config_name: name,
            defines: &NOTHING,
            overrides: &[],
            builtins: Some(builtins),
        }
    }

    #[test]
    fn redefining_a_builtin_without_override_is_an_error() {
        let rst = builtins(&["note"], &[]);
        let extras = defines_directive("note", false);
        let err = resolve(&[parser("rst", &rst), definer("extras", &extras, &[])]).unwrap_err();
        assert!(matches!(
            err,
            DefinitionError::Redefined { ref name, earlier: Origin::Builtin { .. }, ref later, .. }
                if name == "note" && later == "extras"
        ));
        let message = err.to_string();
        assert!(message.contains("rst built-in"), "{message}");
    }

    #[test]
    fn override_of_one_parsers_builtin() {
        let rst = builtins(&["note"], &[]);
        let myst = Builtins::default();
        let extras = defines_directive("note", true);
        let r = resolve(&[
            parser("rst", &rst),
            parser("myst", &myst),
            definer("extras", &extras, &[]),
        ])
        .unwrap();
        assert_eq!(r.replaced.len(), 1);
        assert_eq!(r.replaced[0].by, "extras");
        assert_eq!(
            r.replaced[0].to_string(),
            "extras overrides `note` (rst built-in)"
        );
        assert!(r.syntax.directives.iter().any(|d| d.name == "note"));
    }

    #[test]
    fn builtins_are_the_base_whatever_the_config_order() {
        let rst = builtins(&["note"], &[]);
        let extras = defines_directive("note", false);
        let err = resolve(&[definer("extras", &extras, &[]), parser("rst", &rst)]).unwrap_err();
        assert!(matches!(
            err,
            DefinitionError::Redefined {
                earlier: Origin::Builtin { .. },
                ..
            }
        ));
    }

    #[test]
    fn two_parsers_building_in_one_name_is_not_a_clash() {
        let rst = builtins(&["note"], &["ref"]);
        let myst = builtins(&["note"], &["ref"]);
        let r = resolve(&[parser("rst", &rst), parser("myst", &myst)]).unwrap();
        assert!(r.syntax.directives.is_empty() && r.syntax.roles.is_empty());
        let extras = defines_directive("note", true);
        let r = resolve(&[
            parser("rst", &rst),
            parser("myst", &myst),
            definer("extras", &extras, &[]),
        ])
        .unwrap();
        assert_eq!(
            r.replaced[0].to_string(),
            "extras overrides `note` (rst, myst built-in)"
        );
    }

    #[test]
    fn project_forced_override_replaces_a_builtin() {
        let rst = builtins(&["note"], &[]);
        let extras = defines_directive("note", false);
        let forced = [DefinitionRef::Directive("note".into())];
        let r = resolve(&[parser("rst", &rst), definer("extras", &extras, &forced)]).unwrap();
        assert_eq!(r.replaced.len(), 1);
        assert!(r.unmatched.is_empty());
    }

    #[test]
    fn redefining_an_earlier_plugin_is_an_error() {
        let (a, b) = (
            defines_directive("note", false),
            defines_directive("note", false),
        );
        let err = resolve(&[definer("first", &a, &[]), definer("second", &b, &[])]).unwrap_err();
        let DefinitionError::Redefined {
            kind,
            name,
            earlier,
            later,
        } = &err;
        assert_eq!(
            (*kind, name.as_str(), earlier, later.as_str()),
            (
                "directive",
                "note",
                &Origin::Plugin("first".into()),
                "second"
            )
        );
        let message = err.to_string();
        assert!(
            message.contains("first") && message.contains("second"),
            "{message}"
        );
    }

    #[test]
    fn the_later_definition_needs_the_override() {
        let (plain, flagged) = (
            defines_directive("note", false),
            defines_directive("note", true),
        );
        let resolved = resolve(&[
            definer("first", &plain, &[]),
            definer("second", &flagged, &[]),
        ])
        .unwrap();
        assert_eq!(resolved.syntax.directives.len(), 1);
        resolve(&[
            definer("first", &flagged, &[]),
            definer("second", &plain, &[]),
        ])
        .unwrap_err();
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
        let by: Vec<_> = resolved.replaced.iter().map(|r| r.by.as_str()).collect();
        assert_eq!(by, ["two", "three"]);
    }

    #[test]
    fn redefining_a_core_node_needs_override() {
        let plain = defines_node("admonition", false);
        let err = resolve(&[definer("mine", &plain, &[])]).unwrap_err();
        let DefinitionError::Redefined {
            kind,
            earlier,
            later,
            ..
        } = &err;
        assert_eq!(
            (*kind, earlier, later.as_str()),
            ("node", &Origin::Plugin("lsdocs".into()), "mine")
        );

        let flagged = defines_node("admonition", true);
        let resolved = resolve(&[definer("mine", &flagged, &[])]).unwrap();
        assert_eq!(resolved.node_owners["admonition"], "mine");
        assert_eq!(resolved.replaced.len(), 1);

        let by_project = [DefinitionRef::Node("admonition".into())];
        resolve(&[definer("mine", &plain, &by_project)]).unwrap();
    }

    #[test]
    fn an_override_replacing_nothing_has_no_effect() {
        let a = defines_node("custom:x", true);
        let resolved = resolve(&[definer("mine", &a, &[])]).unwrap();
        assert!(resolved.replaced.is_empty());
        assert_eq!(resolved.node_owners["custom:x"], "mine");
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
        let b = a.clone();
        let err = resolve(&[definer("a", &a, &[]), definer("b", &b, &[])]).unwrap_err();
        assert!(matches!(
            err,
            DefinitionError::Redefined { kind: "role", .. }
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
