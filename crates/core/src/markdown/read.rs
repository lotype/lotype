use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;

use pulldown_cmark::{BlockQuoteKind, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

mod insert;
mod media;
mod toggle;

use self::media::{Description, Media};
use self::toggle::toggle_marker_range;
use super::PAGE_BREAK;
use crate::{AlertKind, Atom, MAX_HEADING_LEVEL, Schema, Span, Value, attr, block};

/// A block to make.
pub(super) struct Node {
    pub(super) block_type: Cow<'static, str>,
    pub(super) attrs: Vec<(Cow<'static, str>, Value)>,
    pub(super) spans: Vec<Span>,
    pub(super) children: Vec<Node>,
    /// What follows the signs that open a fenced block, where it is one.
    pub(super) info: Option<String>,
}

impl Node {
    fn new(block_type: &'static str) -> Self {
        Self::new_cow(block_type.into())
    }

    pub(super) fn new_cow(block_type: Cow<'static, str>) -> Self {
        Self {
            block_type,
            attrs: Vec::new(),
            spans: Vec::new(),
            children: Vec::new(),
            info: None,
        }
    }

    fn with(mut self, key: &'static str, value: impl Into<Value>) -> Self {
        self.attrs.push((key.into(), value.into()));
        self
    }
}

/// The block type a Markdown list item becomes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    Bullet,
    Task(bool),
    Toggle,
}

/// What holds blocks in Markdown.
enum Container {
    Root,
    Quote(Option<BlockQuoteKind>),
    /// The number the next item starts at, for a numbered list.
    List(Option<i64>),
    /// A list item, with its inferred kind and an optional raw-Markdown byte
    /// range for an unescaped leading `[>]` toggle marker still to strip.
    Item {
        kind: ItemKind,
        toggle_prefix: Option<Range<usize>>,
    },
    Table,
    /// A row of a table, the one with its headings included.
    Row,
}

/// The block whose text is being read.
struct Leaf {
    node: Node,
    /// Text read so far outside a single image or file link.
    plain: bool,
    heading: bool,
    media: Option<Media>,
}

#[derive(Default)]
pub(super) struct Reader {
    stack: Vec<(Container, Vec<Node>)>,
    leaf: Option<Leaf>,
    /// The values of each mark in [`MARKS`] that is open, innermost last.
    marks: [Vec<Value>; 4],
    /// Which marks were opened, in order, to close them in turn.
    opened: Vec<usize>,
    described: Option<Description>,
    in_file_link: bool,
    text_block: Cow<'static, str>,
    display_math: Option<String>,
    inline_math: Option<(String, String)>,
    has_toggle: bool,
}

/// The marks Markdown has signs for. Code is not among them: it does not nest.
const MARKS: [&str; 4] = ["bold", "italic", "strike", "link"];
const BOLD: usize = 0;
const ITALIC: usize = 1;
const STRIKE: usize = 2;
const LINK: usize = 3;

impl Reader {
    pub(super) fn for_schema(schema: &Schema) -> Self {
        Self {
            text_block: schema
                .text_block()
                .map(|name| Cow::Owned(name.to_owned()))
                .unwrap_or(Cow::Borrowed(block::PARAGRAPH)),
            display_math: schema
                .display_math_block()
                .map(|spec| spec.name().to_owned()),
            inline_math: schema
                .inline_math_spec()
                .map(|(spec, attr)| (spec.name().to_owned(), attr.to_owned())),
            has_toggle: schema.block_spec(block::TOGGLE_LIST_ITEM).is_some(),
            ..Self::default()
        }
    }

    fn text_node(&self) -> Node {
        Node::new_cow(self.text_block.clone())
    }

    fn active_marks(&self, code: bool) -> BTreeMap<String, Value> {
        let mut marks = BTreeMap::new();
        for (name, values) in MARKS.iter().zip(&self.marks) {
            if let Some(value) = values.last() {
                marks.insert((*name).to_owned(), value.clone());
            }
        }
        if code {
            marks.insert("code".to_owned(), true.into());
        }
        marks
    }

    fn inline_math_event(&mut self, text: &str) {
        let Some((name, attr)) = self.inline_math.clone() else {
            self.plain(&format!("${text}$"), false);
            return;
        };
        if text.is_empty() || self.described.is_some() || self.in_file_link {
            self.plain(&format!("${text}$"), false);
            return;
        }
        if self.leaf.is_none() {
            let node = self.text_node();
            self.open(node);
        }
        let marks = self.active_marks(false);
        let atom = Atom::new(name).attr(&attr, text);
        if let Some(leaf) = &mut self.leaf {
            leaf.node.spans.push(Span::atom(atom, marks));
            leaf.plain = true;
        }
    }

    fn display_math_event(&mut self, text: &str) {
        let in_table = self
            .stack
            .iter()
            .any(|(c, _)| matches!(c, Container::Table | Container::Row));
        let in_heading = self
            .leaf
            .as_ref()
            .is_some_and(|leaf| leaf.heading || leaf.node.block_type == block::HEADING);
        let Some(block_type) = self.display_math.clone() else {
            self.plain(&format!("$${text}$$"), false);
            return;
        };
        if self.described.is_some() || self.in_file_link || in_table || in_heading {
            self.inline_math_event(text.trim());
            return;
        }
        if let Some(leaf) = &self.leaf
            && leaf.node.block_type == self.text_block
            && leaf.node.spans.is_empty()
            && leaf.media.is_none()
            && !leaf.heading
        {
            self.leaf = None;
        } else {
            self.close();
        }
        let mut node = Node {
            block_type: block_type.into(),
            attrs: Vec::new(),
            spans: Vec::new(),
            children: Vec::new(),
            info: None,
        };
        let tex = text.trim();
        if !tex.is_empty() {
            node.spans.push(Span::new(tex, BTreeMap::new()));
        }
        self.push(node);
    }

    fn open(&mut self, node: Node) {
        self.close();
        self.leaf = Some(Leaf {
            node,
            plain: false,
            heading: false,
            media: None,
        });
    }

    /// Ends the block being read. Text in a list item needs no paragraph
    /// around it in Markdown, so one can also end where no tag says so.
    fn close(&mut self) {
        if let Some(leaf) = self.leaf.take() {
            self.push(leaf.into_node());
        }
    }

    fn push(&mut self, node: Node) {
        if let Some((_, nodes)) = self.stack.last_mut() {
            nodes.push(node);
        }
    }

    fn text(&mut self, text: &str, code: bool) {
        if text.is_empty() {
            return;
        }
        if self.leaf.is_none() {
            let node = self.text_node();
            self.open(node);
        }
        // Not from every open mark: emphasis can nest as deep as the text is long.
        let mut marks: BTreeMap<String, Value> = BTreeMap::new();
        for (name, values) in MARKS.iter().zip(&self.marks) {
            if let Some(value) = values.last() {
                marks.insert((*name).to_owned(), value.clone());
            }
        }
        if let Some(described) = &mut self.described {
            described.has_text = true;
        }
        if code {
            marks.insert("code".to_owned(), true.into());
        }
        let Some(leaf) = &mut self.leaf else { return };
        match leaf.node.spans.last_mut() {
            Some(last) if last.atom.is_none() && last.marks == marks => last.text.push_str(text),
            _ => leaf.node.spans.push(Span::new(text, marks)),
        }
    }

    /// Text that can keep a media item from becoming a block.
    fn plain(&mut self, text: &str, code: bool) {
        self.text(text, code);
        if let Some(leaf) = &mut self.leaf {
            leaf.plain |= !text.is_empty() && self.described.is_none() && !self.in_file_link;
        }
    }

    fn mark(&mut self, mark: usize, value: impl Into<Value>) {
        self.marks[mark].push(value.into());
        self.opened.push(mark);
    }

    fn unmark(&mut self) -> Option<Value> {
        self.marks[self.opened.pop()?].pop()
    }

    fn start(&mut self, tag: Tag, markdown: &str, range: Range<usize>) {
        match tag {
            Tag::Paragraph => {
                let node = self.text_node();
                self.open(node);
            }
            // A heading goes in no list item, quote or alert: there it is
            // read as a paragraph, the text of a list item where it leads.
            Tag::Heading { .. } if self.nested() => {
                self.cancel_pending_toggle();
                let node = self.text_node();
                self.open(node);
                if let Some(leaf) = &mut self.leaf {
                    leaf.heading = true;
                }
            }
            Tag::Heading { level, .. } => {
                self.cancel_pending_toggle();
                let level = (level as i64).min(MAX_HEADING_LEVEL);
                self.open(Node::new(block::HEADING).with(attr::LEVEL, level));
            }
            Tag::CodeBlock(kind) => {
                self.cancel_pending_toggle();
                let mut node = Node::new(block::CODE_BLOCK);
                if let CodeBlockKind::Fenced(info) = kind {
                    node.attrs = super::fence::parse_code_info(&info);
                    node.info = Some(info.to_string());
                }
                self.open(node);
            }
            Tag::HtmlBlock => {
                self.cancel_pending_toggle();
                let node = self.text_node();
                self.open(node);
            }
            Tag::BlockQuote(kind) => self.enter(Container::Quote(kind)),
            Tag::List(start) => {
                let start = start.map(|start| i64::try_from(start).unwrap_or(1));
                self.enter(Container::List(start));
            }
            Tag::Item => {
                let unordered = matches!(self.stack.last(), Some((Container::List(None), _)));
                let toggle_prefix = (self.has_toggle && unordered)
                    .then(|| toggle_marker_range(markdown, range))
                    .flatten();
                self.enter(Container::Item {
                    kind: ItemKind::Bullet,
                    toggle_prefix,
                });
            }
            Tag::Table(_) => self.enter(Container::Table),
            Tag::TableHead | Tag::TableRow => self.enter(Container::Row),
            Tag::TableCell => self.open(Node::new(block::TABLE_CELL)),
            Tag::Emphasis => {
                self.cancel_pending_toggle();
                self.mark(ITALIC, true);
            }
            Tag::Strong => {
                self.cancel_pending_toggle();
                self.mark(BOLD, true);
            }
            Tag::Strikethrough => {
                self.cancel_pending_toggle();
                self.mark(STRIKE, true);
            }
            Tag::Link {
                dest_url, title, ..
            } => {
                self.cancel_pending_toggle();
                self.start_link(&dest_url, &title);
            }
            Tag::Image { dest_url, .. } => {
                self.cancel_pending_toggle();
                self.start_image(&dest_url);
            }
            _ => {}
        }
    }

    fn enter(&mut self, container: Container) {
        self.close();
        self.stack.push((container, Vec::new()));
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::Heading(_) => self.close(),
            TagEnd::CodeBlock => {
                if let Some(leaf) = &mut self.leaf
                    && let Some(span) = leaf.node.spans.last_mut()
                    && span.text.ends_with('\n')
                {
                    span.text.pop();
                }
                self.close();
            }
            TagEnd::HtmlBlock => {
                if let Some(leaf) = &mut self.leaf {
                    let html: String = leaf.node.spans.iter().map(|s| s.text.as_str()).collect();
                    if html.trim() == PAGE_BREAK {
                        leaf.node = Node::new(block::PAGE_BREAK);
                    } else if let Some(span) = leaf.node.spans.last_mut() {
                        span.text.truncate(span.text.trim_end().len());
                    }
                }
                self.close();
            }
            TagEnd::BlockQuote(_) | TagEnd::List(_) | TagEnd::Item => self.leave(),
            TagEnd::Table | TagEnd::TableHead | TagEnd::TableRow => self.leave(),
            TagEnd::TableCell => self.close(),
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                self.unmark();
            }
            TagEnd::Link => self.end_link(),
            TagEnd::Image => self.end_image(),
            _ => {}
        }
    }

    /// Whether what is read now goes in a list item, a quote or an alert.
    fn nested(&self) -> bool {
        let nests = |(container, _): &(Container, _)| !matches!(container, Container::Root);
        self.stack.iter().any(nests)
    }

    fn leave(&mut self) {
        self.close();
        let Some((container, mut nodes)) = self.stack.pop() else {
            return;
        };
        let text_block = self.text_block.clone();
        // The first paragraph is the text of a list item or a quote.
        let mut lead = |block_type| {
            let mut node = Node::new(block_type);
            if nodes
                .first()
                .is_some_and(|first| first.block_type == text_block)
            {
                node.spans = nodes.remove(0).spans;
            }
            node.children = std::mem::take(&mut nodes);
            node
        };
        match container {
            Container::Root => self.stack.push((Container::Root, nodes)),
            Container::Table | Container::Row => {
                let row = matches!(container, Container::Row);
                let mut node = Node::new(if row { block::TABLE_ROW } else { block::TABLE });
                node.children = nodes;
                self.push(node);
            }
            Container::List(_) => {
                if let Some((_, parent)) = self.stack.last_mut() {
                    parent.extend(nodes);
                }
            }
            Container::Quote(None) => {
                let node = lead(block::QUOTE);
                self.push(node);
            }
            Container::Quote(Some(kind)) => {
                let kind = match kind {
                    BlockQuoteKind::Note => AlertKind::Note,
                    BlockQuoteKind::Tip => AlertKind::Tip,
                    BlockQuoteKind::Important => AlertKind::Important,
                    BlockQuoteKind::Warning => AlertKind::Warning,
                    BlockQuoteKind::Caution => AlertKind::Caution,
                };
                let mut node = Node::new(block::ALERT).with(attr::KIND, kind.name());
                node.children = nodes;
                self.push(node);
            }
            Container::Item { kind, .. } => {
                let number = match self.stack.last_mut() {
                    Some((Container::List(Some(number)), _)) => Some(std::mem::replace(number, 1)),
                    _ => None,
                };
                let node = match (kind, number) {
                    (ItemKind::Task(checked), _) => {
                        lead(block::CHECK_LIST_ITEM).with(attr::CHECKED, checked)
                    }
                    (ItemKind::Toggle, _) => lead(block::TOGGLE_LIST_ITEM),
                    (ItemKind::Bullet, Some(1)) => lead(block::NUMBERED_LIST_ITEM),
                    (ItemKind::Bullet, Some(start)) => {
                        lead(block::NUMBERED_LIST_ITEM).with(attr::START, start)
                    }
                    (ItemKind::Bullet, None) => lead(block::BULLET_LIST_ITEM),
                };
                self.push(node);
            }
        }
    }

    pub(super) fn read(mut self, markdown: &str) -> Vec<Node> {
        let options = Options::ENABLE_GFM
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_TABLES
            | Options::ENABLE_MATH;
        self.stack.push((Container::Root, Vec::new()));
        for (event, range) in Parser::new_ext(markdown, options).into_offset_iter() {
            match event {
                Event::Start(tag) => self.start(tag, markdown, range),
                Event::End(tag) => self.end(tag),
                Event::Text(text) => {
                    if let Some(rest) = self.strip_toggle_prefix(&text, range) {
                        self.plain(rest, false);
                    }
                }
                Event::Html(text) | Event::InlineHtml(text) => {
                    self.cancel_pending_toggle();
                    self.plain(&text, false);
                }
                Event::Code(text) => {
                    self.cancel_pending_toggle();
                    self.plain(&text, true);
                }
                Event::InlineMath(text) => {
                    self.cancel_pending_toggle();
                    self.inline_math_event(&text);
                }
                Event::DisplayMath(text) => {
                    self.cancel_pending_toggle();
                    self.display_math_event(&text);
                }
                Event::FootnoteReference(label) => {
                    self.cancel_pending_toggle();
                    self.plain(&format!("[^{label}]"), false);
                }
                Event::SoftBreak => {
                    if !self.is_after_toggle_marker() {
                        self.plain(" ", false);
                    }
                }
                Event::HardBreak => self.plain("\n", false),
                Event::Rule => {
                    self.close();
                    self.push(Node::new(block::DIVIDER));
                }
                Event::TaskListMarker(done) => {
                    if let Some((
                        Container::Item {
                            kind,
                            toggle_prefix,
                        },
                        _,
                    )) = self.stack.last_mut()
                    {
                        *kind = ItemKind::Task(done);
                        *toggle_prefix = None;
                    }
                }
            }
        }
        self.close();
        self.stack.pop().map_or_else(Vec::new, |(_, nodes)| nodes)
    }
}
