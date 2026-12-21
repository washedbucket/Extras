//! Cascade's own Markdown parser, mirroring the part of `pulldown-cmark` the workspace uses: `Parser` yields
//! `Event`s for CommonMark plus the common extensions, and `html::push_html` renders them.
#![allow(clippy::type_complexity)]

#[cfg(feature = "html")]
pub mod html;
mod inline;
mod parse;

use std::fmt;
use std::ops::{BitOr, BitOrAssign, Deref};

/// A string that is either borrowed from the input or owned.
#[derive(Clone, Eq)]
pub enum CowStr<'a> {
    Borrowed(&'a str),
    Boxed(Box<str>),
}

impl Deref for CowStr<'_> {
    type Target = str;
    fn deref(&self) -> &str {
        match self {
            CowStr::Borrowed(s) => s,
            CowStr::Boxed(s) => s,
        }
    }
}

impl AsRef<str> for CowStr<'_> {
    fn as_ref(&self) -> &str {
        self
    }
}

impl<'a> CowStr<'a> {
    pub fn into_string(self) -> String {
        match self {
            CowStr::Borrowed(s) => s.to_string(),
            CowStr::Boxed(s) => s.into(),
        }
    }

    pub fn into_static(self) -> CowStr<'static> {
        CowStr::Boxed(self.into_string().into())
    }
}

impl PartialEq for CowStr<'_> {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl std::hash::Hash for CowStr<'_> {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        (**self).hash(h)
    }
}

impl fmt::Debug for CowStr<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl fmt::Display for CowStr<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self)
    }
}

impl<'a> From<&'a str> for CowStr<'a> {
    fn from(s: &'a str) -> Self {
        CowStr::Borrowed(s)
    }
}

impl From<String> for CowStr<'_> {
    fn from(s: String) -> Self {
        CowStr::Boxed(s.into())
    }
}

impl From<char> for CowStr<'_> {
    fn from(c: char) -> Self {
        CowStr::Boxed(c.to_string().into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum HeadingLevel {
    H1 = 1,
    H2,
    H3,
    H4,
    H5,
    H6,
}

impl HeadingLevel {
    pub(crate) fn from_u8(n: u8) -> HeadingLevel {
        match n {
            1 => HeadingLevel::H1,
            2 => HeadingLevel::H2,
            3 => HeadingLevel::H3,
            4 => HeadingLevel::H4,
            5 => HeadingLevel::H5,
            _ => HeadingLevel::H6,
        }
    }
}

impl fmt::Display for HeadingLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "h{}", *self as u8)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Alignment {
    None,
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlockQuoteKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum CodeBlockKind<'a> {
    Indented,
    Fenced(CowStr<'a>),
}

impl CodeBlockKind<'_> {
    pub fn is_indented(&self) -> bool {
        matches!(self, CodeBlockKind::Indented)
    }

    pub fn is_fenced(&self) -> bool {
        matches!(self, CodeBlockKind::Fenced(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MetadataBlockKind {
    YamlStyle,
    PlusesStyle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LinkType {
    Inline,
    Reference,
    ReferenceUnknown,
    Collapsed,
    CollapsedUnknown,
    Shortcut,
    ShortcutUnknown,
    Autolink,
    Email,
    WikiLink { has_pothole: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Tag<'a> {
    Paragraph,
    Heading {
        level: HeadingLevel,
        id: Option<CowStr<'a>>,
        classes: Vec<CowStr<'a>>,
        attrs: Vec<(CowStr<'a>, Option<CowStr<'a>>)>,
    },
    BlockQuote(Option<BlockQuoteKind>),
    CodeBlock(CodeBlockKind<'a>),
    HtmlBlock,
    List(Option<u64>),
    Item,
    FootnoteDefinition(CowStr<'a>),
    DefinitionList,
    DefinitionListTitle,
    DefinitionListDefinition,
    Table(Vec<Alignment>),
    TableHead,
    TableRow,
    TableCell,
    Emphasis,
    Strong,
    Strikethrough,
    Superscript,
    Subscript,
    Link {
        link_type: LinkType,
        dest_url: CowStr<'a>,
        title: CowStr<'a>,
        id: CowStr<'a>,
    },
    Image {
        link_type: LinkType,
        dest_url: CowStr<'a>,
        title: CowStr<'a>,
        id: CowStr<'a>,
    },
    MetadataBlock(MetadataBlockKind),
}

impl Tag<'_> {
    pub fn to_end(&self) -> TagEnd {
        match self {
            Tag::Paragraph => TagEnd::Paragraph,
            Tag::Heading { level, .. } => TagEnd::Heading(*level),
            Tag::BlockQuote(k) => TagEnd::BlockQuote(*k),
            Tag::CodeBlock(_) => TagEnd::CodeBlock,
            Tag::HtmlBlock => TagEnd::HtmlBlock,
            Tag::List(n) => TagEnd::List(n.is_some()),
            Tag::Item => TagEnd::Item,
            Tag::FootnoteDefinition(_) => TagEnd::FootnoteDefinition,
            Tag::DefinitionList => TagEnd::DefinitionList,
            Tag::DefinitionListTitle => TagEnd::DefinitionListTitle,
            Tag::DefinitionListDefinition => TagEnd::DefinitionListDefinition,
            Tag::Table(_) => TagEnd::Table,
            Tag::TableHead => TagEnd::TableHead,
            Tag::TableRow => TagEnd::TableRow,
            Tag::TableCell => TagEnd::TableCell,
            Tag::Emphasis => TagEnd::Emphasis,
            Tag::Strong => TagEnd::Strong,
            Tag::Strikethrough => TagEnd::Strikethrough,
            Tag::Superscript => TagEnd::Superscript,
            Tag::Subscript => TagEnd::Subscript,
            Tag::Link { .. } => TagEnd::Link,
            Tag::Image { .. } => TagEnd::Image,
            Tag::MetadataBlock(k) => TagEnd::MetadataBlock(*k),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TagEnd {
    Paragraph,
    Heading(HeadingLevel),
    BlockQuote(Option<BlockQuoteKind>),
    CodeBlock,
    HtmlBlock,
    /// `true` for an ordered list.
    List(bool),
    Item,
    FootnoteDefinition,
    DefinitionList,
    DefinitionListTitle,
    DefinitionListDefinition,
    Table,
    TableHead,
    TableRow,
    TableCell,
    Emphasis,
    Strong,
    Strikethrough,
    Superscript,
    Subscript,
    Link,
    Image,
    MetadataBlock(MetadataBlockKind),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event<'a> {
    Start(Tag<'a>),
    End(TagEnd),
    Text(CowStr<'a>),
    Code(CowStr<'a>),
    InlineMath(CowStr<'a>),
    DisplayMath(CowStr<'a>),
    Html(CowStr<'a>),
    InlineHtml(CowStr<'a>),
    FootnoteReference(CowStr<'a>),
    SoftBreak,
    HardBreak,
    Rule,
    TaskListMarker(bool),
}

/// Extension switches, a bit set like the original's `bitflags` type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Options(u32);

impl Options {
    pub const ENABLE_TABLES: Options = Options(1 << 1);
    pub const ENABLE_FOOTNOTES: Options = Options(1 << 2);
    pub const ENABLE_STRIKETHROUGH: Options = Options(1 << 3);
    pub const ENABLE_TASKLISTS: Options = Options(1 << 4);
    pub const ENABLE_SMART_PUNCTUATION: Options = Options(1 << 5);
    pub const ENABLE_HEADING_ATTRIBUTES: Options = Options(1 << 6);
    pub const ENABLE_YAML_STYLE_METADATA_BLOCKS: Options = Options(1 << 7);
    pub const ENABLE_PLUSES_DELIMITED_METADATA_BLOCKS: Options = Options(1 << 8);
    pub const ENABLE_OLD_FOOTNOTES: Options = Options((1 << 9) | (1 << 2));
    pub const ENABLE_MATH: Options = Options(1 << 10);
    pub const ENABLE_GFM: Options = Options(1 << 11);
    pub const ENABLE_DEFINITION_LIST: Options = Options(1 << 12);
    pub const ENABLE_SUPERSCRIPT: Options = Options(1 << 13);
    pub const ENABLE_SUBSCRIPT: Options = Options(1 << 14);
    pub const ENABLE_WIKILINKS: Options = Options(1 << 15);

    pub const fn empty() -> Options {
        Options(0)
    }

    pub const fn all() -> Options {
        Options(0xfffe)
    }

    pub const fn bits(&self) -> u32 {
        self.0
    }

    pub const fn from_bits_truncate(bits: u32) -> Options {
        Options(bits & 0xfffe)
    }

    pub const fn is_empty(&self) -> bool {
        self.0 == 0
    }

    pub const fn contains(&self, other: Options) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn intersects(&self, other: Options) -> bool {
        self.0 & other.0 != 0
    }

    pub fn insert(&mut self, other: Options) {
        self.0 |= other.0;
    }

    pub fn remove(&mut self, other: Options) {
        self.0 &= !other.0;
    }

    pub fn toggle(&mut self, other: Options) {
        self.0 ^= other.0;
    }

    pub fn set(&mut self, other: Options, on: bool) {
        if on { self.insert(other) } else { self.remove(other) }
    }
}

impl BitOr for Options {
    type Output = Options;
    fn bitor(self, rhs: Options) -> Options {
        Options(self.0 | rhs.0)
    }
}

impl BitOrAssign for Options {
    fn bitor_assign(&mut self, rhs: Options) {
        self.0 |= rhs.0;
    }
}

/// Parses Markdown into a stream of events.
pub struct Parser<'input> {
    events: parse::Events<'input>,
}

impl<'input> Parser<'input> {
    pub fn new(text: &'input str) -> Parser<'input> {
        Parser::new_ext(text, Options::empty())
    }

    pub fn new_ext(text: &'input str, options: Options) -> Parser<'input> {
        // Current limit: the whole document is parsed up front, upgrade to incremental events if huge inputs must stream.
        Parser { events: parse::parse(text, options) }
    }
}

impl<'input> Iterator for Parser<'input> {
    type Item = Event<'input>;
    fn next(&mut self) -> Option<Event<'input>> {
        self.events.next()
    }
}
