//! Attributes: conditional compilation, derives and the few that change an API.

use std::collections::BTreeSet;
use std::fmt;

/// One parsed attribute, such as `cfg(all(unix, feature = "x"))`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Meta {
    pub path: String,
    pub arguments: Vec<Meta>,
    pub value: Option<String>,
}

impl fmt::Display for Meta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.path)?;
        if let Some(value) = &self.value {
            write!(f, " = \"{value}\"")?;
        }
        if !self.arguments.is_empty() {
            let arguments: Vec<String> = self.arguments.iter().map(ToString::to_string).collect();
            write!(f, "({})", arguments.join(", "))?;
        }
        Ok(())
    }
}

impl Meta {
    /// Parses the text between an attribute's brackets.
    pub fn parse(text: &str) -> Option<Self> {
        let mut tokens = tokens(text).into_iter().peekable();
        meta(&mut tokens)
    }

    /// The options of a `cfg` predicate that no compiler sets by itself, and that the
    /// context does not set. A build script can set one.
    pub fn unset_options(&self, cfg: &BTreeSet<String>) -> Vec<String> {
        const KNOWN: &[&str] = &[
            "debug_assertions",
            "docsrs",
            "doc",
            "doctest",
            "false",
            "feature",
            "fmt_debug",
            "miri",
            "overflow_checks",
            "panic",
            "proc_macro",
            "relocation_model",
            "sanitize",
            "test",
            "true",
            "ub_checks",
            "unix",
            "version",
            "windows",
        ];
        match self.path.as_str() {
            "all" | "any" | "not" => self
                .arguments
                .iter()
                .flat_map(|a| a.unset_options(cfg))
                .collect(),
            name if KNOWN.contains(&name) || name.starts_with("target_") || self.holds(cfg) => {
                Vec::new()
            }
            name => vec![match &self.value {
                Some(value) => format!("{name}=\"{value}\""),
                None => name.to_owned(),
            }],
        }
    }

    /// The options without which a predicate does not hold, and that a build script
    /// could set.
    fn missing_options(&self, cfg: &BTreeSet<String>) -> Vec<String> {
        let unset = self.unset_options(cfg);
        let mut all = cfg.clone();
        all.extend(unset.iter().cloned());
        if !self.holds(cfg) && self.holds(&all) {
            unset
        } else {
            Vec::new()
        }
    }

    /// Whether a `cfg` predicate holds.
    pub fn holds(&self, cfg: &BTreeSet<String>) -> bool {
        let mut arguments = self.arguments.iter();
        match self.path.as_str() {
            "all" => arguments.all(|a| a.holds(cfg)),
            "any" => arguments.any(|a| a.holds(cfg)),
            "not" => !arguments.any(|a| a.holds(cfg)),
            "true" => true,
            "false" => false,
            name => match &self.value {
                Some(value) => cfg.contains(&format!("{name}=\"{value}\"")),
                None => cfg.contains(name),
            },
        }
    }
}

type Tokens = std::iter::Peekable<std::vec::IntoIter<String>>;

fn tokens(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_whitespace() {
            continue;
        }
        let mut token = String::from(c);
        if c == '"' {
            while let Some(next) = chars.next() {
                token.push(next);
                match next {
                    '\\' => token.extend(chars.next()),
                    '"' => break,
                    _ => {}
                }
            }
        } else if c.is_alphanumeric() || c == '_' || c == ':' {
            while let Some(next) =
                chars.next_if(|n| n.is_alphanumeric() || *n == '_' || *n == ':' || *n == '#')
            {
                token.push(next);
            }
        }
        out.push(token);
    }
    out
}

fn meta(tokens: &mut Tokens) -> Option<Meta> {
    let path = tokens.next()?;
    if path == "unsafe" && tokens.peek().is_some_and(|t| t == "(") {
        tokens.next();
        return meta(tokens);
    }
    let mut out = Meta {
        path: path.trim_start_matches("::").to_owned(),
        arguments: Vec::new(),
        value: None,
    };
    match tokens.peek().map(String::as_str) {
        Some("=") => {
            tokens.next();
            let value = tokens.next()?;
            out.value = Some(value.trim_matches('"').to_owned());
        }
        Some("(") => {
            tokens.next();
            while let Some(token) = tokens.peek() {
                match token.as_str() {
                    ")" => {
                        tokens.next();
                        break;
                    }
                    "," => {
                        tokens.next();
                    }
                    _ => out.arguments.extend(meta(tokens)),
                }
            }
        }
        _ => {}
    }
    Some(out)
}

/// What an item's attributes say, in one context.
#[derive(Debug, Clone, Default)]
pub(super) struct Attributes(pub Vec<Meta>);

impl Attributes {
    /// Adds an attribute. `cfg_attr` adds the attributes it holds, when it does. One that
    /// a build script could turn on stays as it is, when it can change an API.
    pub fn add(&mut self, attribute: Meta, cfg: &BTreeSet<String>) {
        if attribute.path != "cfg_attr" {
            self.0.push(attribute);
            return;
        }
        let Some((predicate, held)) = attribute.arguments.split_first() else {
            return;
        };
        if predicate.holds(cfg) {
            for attribute in held {
                self.add(attribute.clone(), cfg);
            }
        } else if !predicate.missing_options(cfg).is_empty() && held.iter().any(changes_an_api) {
            self.0.push(attribute);
        }
    }

    pub fn enabled(&self, cfg: &BTreeSet<String>) -> bool {
        self.named("cfg")
            .all(|a| a.arguments.iter().all(|p| p.holds(cfg)))
    }

    /// The options that a build script could set to enable a disabled item, or to change
    /// an enabled one.
    pub fn unset_options(&self, cfg: &BTreeSet<String>) -> Vec<String> {
        if self.enabled(cfg) {
            return self
                .named("cfg_attr")
                .flat_map(|a| a.arguments.first())
                .flat_map(|predicate| predicate.missing_options(cfg))
                .collect();
        }
        let unset: Vec<String> = self
            .named("cfg")
            .flat_map(|a| &a.arguments)
            .flat_map(|p| p.unset_options(cfg))
            .collect();
        let mut all = cfg.clone();
        all.extend(unset.iter().cloned());
        if self.enabled(&all) {
            unset
        } else {
            Vec::new()
        }
    }

    /// Whether the source does not have the last word on the item: a procedural macro
    /// has it, or a build script.
    pub fn can_rewrite(&self) -> bool {
        self.has("cfg_attr") || self.macros().next().is_some()
    }

    pub fn named<'s>(&'s self, name: &'s str) -> impl Iterator<Item = &'s Meta> {
        self.0.iter().filter(move |a| a.path == name)
    }

    pub fn has(&self, name: &str) -> bool {
        self.named(name).next().is_some()
    }

    pub fn derives(&self) -> impl Iterator<Item = &str> {
        self.named("derive")
            .flat_map(|a| a.arguments.iter().map(|d| d.path.as_str()))
    }

    /// The attributes that a procedural macro must define, which can rewrite the
    /// item. A derive's helper attribute looks the same and rewrites nothing, so
    /// an item with a derive that is not standard has none.
    pub fn macros(&self) -> impl Iterator<Item = &str> {
        let helpers = self
            .derives()
            .any(|d| super::standard::derive(d.rsplit("::").next().unwrap_or(d)).is_none());
        self.0
            .iter()
            .map(|a| a.path.as_str())
            .filter(move |path| !helpers && !is_builtin(path))
    }
}

/// Whether an attribute says something that a consumer can notice.
fn changes_an_api(attribute: &Meta) -> bool {
    matches!(
        attribute.path.as_str(),
        "derive" | "non_exhaustive" | "repr" | "cfg" | "cfg_attr" | "macro_export"
    ) || !is_builtin(&attribute.path)
}

fn is_builtin(path: &str) -> bool {
    const TOOLS: &[&str] = &["clippy", "diagnostic", "miri", "rust_analyzer", "rustfmt"];
    const BUILTIN: &[&str] = &[
        "allow",
        "automatically_derived",
        "cfg",
        "cfg_attr",
        "cold",
        "coverage",
        "crate_name",
        "crate_type",
        "debugger_visualizer",
        "default",
        "deny",
        "deprecated",
        "derive",
        "doc",
        "expect",
        "export_name",
        "feature",
        "forbid",
        "global_allocator",
        "ignore",
        "inline",
        "instruction_set",
        "link",
        "link_name",
        "link_ordinal",
        "link_section",
        "macro_export",
        "macro_use",
        "must_use",
        "naked",
        "no_builtins",
        "no_implicit_prelude",
        "no_link",
        "no_main",
        "no_mangle",
        "no_std",
        "non_exhaustive",
        "panic_handler",
        "path",
        "proc_macro",
        "proc_macro_attribute",
        "proc_macro_derive",
        "recursion_limit",
        "repr",
        "should_panic",
        "target_feature",
        "test",
        "track_caller",
        "type_length_limit",
        "used",
        "warn",
        "windows_subsystem",
    ];
    BUILTIN.contains(&path)
        || path
            .split_once("::")
            .is_some_and(|(tool, _)| TOOLS.contains(&tool))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    #[test]
    fn predicates_read_names_values_and_combinations() {
        let predicate =
            Meta::parse(r#"all(unix, not(test), any(feature = "x", feature = "y"))"#).unwrap();
        assert!(predicate.holds(&cfg(&["unix", "feature=\"y\""])));
        assert!(!predicate.holds(&cfg(&["unix", "test", "feature=\"y\""])));
        assert!(!predicate.holds(&cfg(&["unix"])));
    }

    #[test]
    fn cfg_attr_adds_its_attributes_only_when_it_holds() {
        let attribute = Meta::parse(r#"cfg_attr(feature = "serde", derive(Serialize, Clone))"#);
        let mut on = Attributes::default();
        on.add(attribute.clone().unwrap(), &cfg(&["feature=\"serde\""]));
        assert_eq!(on.derives().collect::<Vec<_>>(), ["Serialize", "Clone"]);
        let mut off = Attributes::default();
        off.add(attribute.unwrap(), &cfg(&[]));
        assert_eq!(off.derives().count(), 0);
    }
}
