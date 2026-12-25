//! The source an extractor reads, parsed when it is first asked for.

use std::cell::OnceCell;
use std::collections::BTreeMap;

use tree_sitter::{Node, Parser, Tree};

use crate::Analysis;

/// One file.
pub(super) struct Source<'a> {
    pub path: &'a str,
    pub text: &'a str,
    tree: OnceCell<Option<Tree>>,
}

impl Source<'_> {
    /// The root of the file's syntax tree. `None` when no grammar reads it.
    pub fn root(&self) -> Option<Node<'_>> {
        self.tree
            .get_or_init(|| {
                let language = crate::lang::for_path(self.path)?;
                let mut parser = Parser::new();
                parser.set_language(&(language.grammar)()).ok()?;
                parser.parse(self.text, None)
            })
            .as_ref()
            .map(Tree::root_node)
    }

    pub fn text_of(&self, node: Node<'_>) -> &str {
        &self.text[node.byte_range()]
    }
}

/// The analysis's source files by repository-relative path.
pub(super) struct Sources<'a>(BTreeMap<&'a str, Source<'a>>);

impl<'a> Sources<'a> {
    pub fn new(analysis: &'a Analysis) -> Self {
        Self(
            analysis
                .sources
                .iter()
                .map(|(path, text)| {
                    let source = Source {
                        path,
                        text,
                        tree: OnceCell::new(),
                    };
                    (path.as_str(), source)
                })
                .collect(),
        )
    }

    pub fn all(&self) -> impl Iterator<Item = &Source<'a>> {
        self.0.values()
    }

    pub fn get(&self, path: &str) -> Option<&Source<'a>> {
        self.0.get(path)
    }
}

/// A node's named children that are not comments.
pub(super) fn children<'t>(node: Node<'t>) -> Vec<Node<'t>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|child| !child.is_extra())
        .collect()
}

/// A node's first child of a kind.
pub(super) fn child_of<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).find(|c| c.kind() == kind);
    found
}

/// Joins a directory and a relative path, resolving `.` and `..`. `None` when the
/// path leaves the repository.
pub(super) fn join(directory: &str, relative: &str) -> Option<String> {
    let mut segments: Vec<&str> = directory.split('/').filter(|s| !s.is_empty()).collect();
    for segment in relative.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            segment => segments.push(segment),
        }
    }
    Some(segments.join("/"))
}

/// The directory of a file.
pub(super) fn directory(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(directory, _)| directory)
}
