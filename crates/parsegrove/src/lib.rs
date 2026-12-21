//! Cascade's own syntax trees, mirroring the part of the `tree-sitter` 0.25 API the workspace uses: `Parser`,
//! `Language`, `Tree`, `Node` and `TreeCursor`. Grammars are hand-written Rust (the `tree-sitter-*` crates under
//! `own/`), built on the shared lexer and expression engine in `grammar`. They produce named nodes with
//! tree-sitter's node kinds and field names for definitions and calls, which is what the project map reads; they
//! are not full grammars.

pub mod grammar;

use std::fmt;
use std::sync::Arc;

/// A zero-based row and byte column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Point {
    pub row: usize,
    pub column: usize,
}

impl Point {
    pub fn new(row: usize, column: usize) -> Point {
        Point { row, column }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Range {
    pub start_byte: usize,
    pub end_byte: usize,
    pub start_point: Point,
    pub end_point: Point,
}

/// A grammar: its name and the function that parses source into a tree.
pub struct Grammar {
    pub name: &'static str,
    pub parse: fn(&str) -> grammar::Built,
}

/// What a grammar crate exports as `LANGUAGE`; converts into a `Language`.
#[derive(Clone, Copy)]
pub struct LanguageFn(&'static Grammar);

impl LanguageFn {
    pub const fn new(grammar: &'static Grammar) -> LanguageFn {
        LanguageFn(grammar)
    }
}

impl From<LanguageFn> for Language {
    fn from(f: LanguageFn) -> Language {
        Language(f.0)
    }
}

#[derive(Clone, Copy)]
pub struct Language(&'static Grammar);

impl Language {
    pub fn new(f: LanguageFn) -> Language {
        Language(f.0)
    }

    pub fn name(&self) -> Option<&'static str> {
        Some(self.0.name)
    }

    pub fn abi_version(&self) -> usize {
        LANGUAGE_VERSION
    }
}

impl PartialEq for Language {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.0, other.0)
    }
}

impl Eq for Language {}

impl fmt::Debug for Language {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Language({})", self.0.name)
    }
}

pub const LANGUAGE_VERSION: usize = 15;
pub const MIN_COMPATIBLE_LANGUAGE_VERSION: usize = 13;

/// A language could not be set (kept for API parity; every bundled grammar is accepted).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageError {
    pub version: usize,
}

impl fmt::Display for LanguageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "incompatible language version {}", self.version)
    }
}

impl std::error::Error for LanguageError {}

#[derive(Default)]
pub struct Parser {
    language: Option<Language>,
}

impl Parser {
    pub fn new() -> Parser {
        Parser::default()
    }

    pub fn set_language(&mut self, language: &Language) -> Result<(), LanguageError> {
        self.language = Some(*language);
        Ok(())
    }

    pub fn language(&self) -> Option<Language> {
        self.language
    }

    /// Parses source text. The old tree is accepted for API parity; parsing always starts fresh.
    pub fn parse(&mut self, text: impl AsRef<[u8]>, _old_tree: Option<&Tree>) -> Option<Tree> {
        let language = self.language?;
        let text = String::from_utf8_lossy(text.as_ref()).into_owned();
        let built = (language.0.parse)(&text);
        Some(Tree {
            inner: Arc::new(TreeInner {
                nodes: built.nodes,
                error: built.error,
                language,
                lines: grammar::line_starts(&text),
            }),
        })
    }

    pub fn reset(&mut self) {}
}

pub(crate) struct TreeInner {
    nodes: Vec<grammar::NodeData>,
    error: bool,
    language: Language,
    lines: Vec<usize>,
}

impl TreeInner {
    fn point(&self, byte: usize) -> Point {
        let row = self.lines.partition_point(|&s| s <= byte).saturating_sub(1);
        Point { row, column: byte - self.lines.get(row).copied().unwrap_or(0) }
    }
}

#[derive(Clone)]
pub struct Tree {
    inner: Arc<TreeInner>,
}

impl Tree {
    pub fn root_node(&self) -> Node<'_> {
        Node { tree: &self.inner, id: 0 }
    }

    pub fn language(&self) -> Language {
        self.inner.language
    }

    pub fn walk(&self) -> TreeCursor<'_> {
        self.root_node().walk()
    }
}

impl fmt::Debug for Tree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Tree {{ root: {} }}", self.root_node().to_sexp())
    }
}

#[derive(Clone, Copy)]
pub struct Node<'tree> {
    tree: &'tree TreeInner,
    id: usize,
}

impl PartialEq for Node<'_> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.tree, other.tree) && self.id == other.id
    }
}

impl Eq for Node<'_> {}

impl fmt::Debug for Node<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{{Node {} {:?} - {:?}}}", self.kind(), self.start_position(), self.end_position())
    }
}

impl<'tree> Node<'tree> {
    fn data(&self) -> &'tree grammar::NodeData {
        &self.tree.nodes[self.id]
    }

    fn at(&self, id: usize) -> Node<'tree> {
        Node { tree: self.tree, id }
    }

    pub fn id(&self) -> usize {
        self.id
    }

    pub fn kind(&self) -> &'static str {
        self.data().kind
    }

    pub fn grammar_name(&self) -> &'static str {
        self.data().kind
    }

    pub fn is_named(&self) -> bool {
        true
    }

    pub fn is_extra(&self) -> bool {
        false
    }

    pub fn is_missing(&self) -> bool {
        false
    }

    pub fn is_error(&self) -> bool {
        self.data().kind == "ERROR"
    }

    pub fn has_error(&self) -> bool {
        if self.id == 0 && self.tree.error {
            return true;
        }
        self.is_error() || self.data().children.iter().any(|&c| self.at(c).has_error())
    }

    pub fn start_byte(&self) -> usize {
        self.data().start
    }

    pub fn end_byte(&self) -> usize {
        self.data().end
    }

    pub fn byte_range(&self) -> std::ops::Range<usize> {
        self.start_byte()..self.end_byte()
    }

    pub fn start_position(&self) -> Point {
        self.tree.point(self.data().start)
    }

    /// The position just past the node, as tree-sitter reports it.
    pub fn end_position(&self) -> Point {
        self.tree.point(self.data().end)
    }

    pub fn range(&self) -> Range {
        Range {
            start_byte: self.start_byte(),
            end_byte: self.end_byte(),
            start_point: self.start_position(),
            end_point: self.end_position(),
        }
    }

    pub fn child_count(&self) -> usize {
        self.data().children.len()
    }

    pub fn named_child_count(&self) -> usize {
        self.child_count()
    }

    pub fn child(&self, i: usize) -> Option<Node<'tree>> {
        self.data().children.get(i).map(|&c| self.at(c))
    }

    pub fn named_child(&self, i: usize) -> Option<Node<'tree>> {
        self.child(i)
    }

    pub fn child_by_field_name(&self, field: impl AsRef<[u8]>) -> Option<Node<'tree>> {
        let f = field.as_ref();
        self.data().fields.iter().find(|(name, _)| name.as_bytes() == f).map(|(_, c)| self.at(*c))
    }

    pub fn children_by_field_name<'c>(
        &self,
        field: &str,
        _cursor: &'c mut TreeCursor<'tree>,
    ) -> impl Iterator<Item = Node<'tree>> + 'c {
        let me = *self;
        let field = field.to_string();
        self.data().fields.iter().filter(move |(name, _)| *name == field).map(move |(_, c)| me.at(*c))
    }

    pub fn field_name_for_child(&self, i: u32) -> Option<&'static str> {
        let child = *self.data().children.get(i as usize)?;
        self.data().fields.iter().find(|(_, c)| *c == child).map(|(n, _)| *n)
    }

    pub fn children<'c>(&self, _cursor: &'c mut TreeCursor<'tree>) -> impl ExactSizeIterator<Item = Node<'tree>> + 'c {
        let me = *self;
        self.data().children.iter().map(move |&c| me.at(c))
    }

    pub fn named_children<'c>(
        &self,
        cursor: &'c mut TreeCursor<'tree>,
    ) -> impl ExactSizeIterator<Item = Node<'tree>> + 'c {
        self.children(cursor)
    }

    pub fn parent(&self) -> Option<Node<'tree>> {
        self.data().parent.map(|p| self.at(p))
    }

    fn siblings(&self) -> Option<(&'tree [usize], usize)> {
        let parent = self.data().parent?;
        let list = &self.tree.nodes[parent].children;
        let i = list.iter().position(|&c| c == self.id)?;
        Some((list.as_slice(), i))
    }

    pub fn next_sibling(&self) -> Option<Node<'tree>> {
        let (list, i) = self.siblings()?;
        list.get(i + 1).map(|&c| self.at(c))
    }

    pub fn prev_sibling(&self) -> Option<Node<'tree>> {
        let (list, i) = self.siblings()?;
        i.checked_sub(1).map(|k| self.at(list[k]))
    }

    pub fn next_named_sibling(&self) -> Option<Node<'tree>> {
        self.next_sibling()
    }

    pub fn prev_named_sibling(&self) -> Option<Node<'tree>> {
        self.prev_sibling()
    }

    pub fn utf8_text<'a>(&self, source: &'a [u8]) -> Result<&'a str, std::str::Utf8Error> {
        let (s, e) = (self.start_byte().min(source.len()), self.end_byte().min(source.len()));
        std::str::from_utf8(&source[s..e])
    }

    pub fn utf16_text<'a>(&self, source: &'a [u16]) -> &'a [u16] {
        &source[self.start_byte().min(source.len())..self.end_byte().min(source.len())]
    }

    pub fn walk(&self) -> TreeCursor<'tree> {
        TreeCursor { node: *self, root: self.id }
    }

    pub fn to_sexp(&self) -> String {
        let mut s = format!("({}", self.kind());
        for &c in &self.data().children {
            let child = self.at(c);
            match self.data().fields.iter().find(|(_, id)| *id == c) {
                Some((f, _)) => s.push_str(&format!(" {f}: {}", child.to_sexp())),
                None => s.push_str(&format!(" {}", child.to_sexp())),
            }
        }
        s.push(')');
        s
    }

    pub fn descendant_for_byte_range(&self, start: usize, end: usize) -> Option<Node<'tree>> {
        if start < self.start_byte() || end > self.end_byte() {
            return None;
        }
        for &c in &self.data().children {
            if let Some(d) = self.at(c).descendant_for_byte_range(start, end) {
                return Some(d);
            }
        }
        Some(*self)
    }

    pub fn named_descendant_for_byte_range(&self, start: usize, end: usize) -> Option<Node<'tree>> {
        self.descendant_for_byte_range(start, end)
    }
}

/// Walks a tree from a node, never above it.
#[derive(Clone)]
pub struct TreeCursor<'tree> {
    node: Node<'tree>,
    root: usize,
}

impl<'tree> TreeCursor<'tree> {
    pub fn node(&self) -> Node<'tree> {
        self.node
    }

    pub fn field_name(&self) -> Option<&'static str> {
        let parent = self.node.parent()?;
        parent.data().fields.iter().find(|(_, c)| *c == self.node.id).map(|(n, _)| *n)
    }

    pub fn goto_first_child(&mut self) -> bool {
        match self.node.child(0) {
            Some(c) => {
                self.node = c;
                true
            }
            None => false,
        }
    }

    pub fn goto_last_child(&mut self) -> bool {
        match self.node.child_count().checked_sub(1).and_then(|i| self.node.child(i)) {
            Some(c) => {
                self.node = c;
                true
            }
            None => false,
        }
    }

    pub fn goto_next_sibling(&mut self) -> bool {
        if self.node.id == self.root {
            return false;
        }
        match self.node.next_sibling() {
            Some(s) => {
                self.node = s;
                true
            }
            None => false,
        }
    }

    pub fn goto_previous_sibling(&mut self) -> bool {
        if self.node.id == self.root {
            return false;
        }
        match self.node.prev_sibling() {
            Some(s) => {
                self.node = s;
                true
            }
            None => false,
        }
    }

    pub fn goto_parent(&mut self) -> bool {
        if self.node.id == self.root {
            return false;
        }
        match self.node.parent() {
            Some(p) => {
                self.node = p;
                true
            }
            None => false,
        }
    }

    pub fn reset(&mut self, node: Node<'tree>) {
        self.node = node;
        self.root = node.id;
    }

    pub fn depth(&self) -> u32 {
        let mut d = 0;
        let mut n = self.node;
        while n.id != self.root {
            match n.parent() {
                Some(p) => {
                    n = p;
                    d += 1;
                }
                None => break,
            }
        }
        d
    }
}
