//! Whether a message would take minutes to show. The time grows with the square of how deep its tags are, and a few bytes can ask the
//! browser to make the same tags again and again. The only sure way to know is to build the tree, and to stop when it is too much.

use html5ever::{
    interface::{ElemName, ElementFlags, NodeOrText, QuirksMode, TreeSink},
    local_name, ns, parse_fragment,
    tendril::{StrTendril, TendrilSink},
    Attribute, LocalName, Namespace, ParseOpts, QualName,
};
use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::HashMap,
    mem,
};

/// Browsers show about 500 levels.
const DEEPEST: usize = 500;
/// How many tags and attributes may be made that are not in the message.
const MOST_REPEATED: usize = 100_000;
/// How many bytes longer the attributes may be than the message.
const MOST_BYTES: usize = 5_000_000;
/// How many bytes the library may read again while it writes the text. This takes about a second.
const MOST_REREAD: usize = 10_000_000_000;
/// How many characters that are written in another way the texts of a message may have, all together. Each takes time of its own.
const MOST_SIGNS: usize = 1_000_000;
/// The same for one attribute, which cannot be split as text can.
const MOST_REREAD_IN_ONE: usize = 1_000_000_000;
/// How many tags and attributes the texts of a message may have, all together. More take seconds to show. A large newsletter has
/// a tenth of this.
const MOST_NODES: usize = 500_000;
/// How many bytes the styles of a message may have, all together. A large newsletter has a tenth of this.
const MOST_STYLES: usize = 2_000_000;
/// How many bytes are read between two looks at the tree.
const STEP: usize = 1024;

/// How much more the texts of a message may still make, all together.
pub struct Growth {
    repeated: usize,
    pub bytes: usize,
    reread: usize,
    nodes: usize,
    signs: usize,
    styles: usize,
}

impl Default for Growth {
    fn default() -> Growth {
        Growth {
            repeated: MOST_REPEATED,
            bytes: MOST_BYTES,
            reread: MOST_REREAD,
            nodes: MOST_NODES,
            signs: MOST_SIGNS,
            styles: MOST_STYLES,
        }
    }
}

impl Growth {
    /// Takes the styles of a text from what is left, or leaves that as it is when there are too many.
    pub fn allows_styles(&mut self, bytes: usize) -> bool {
        let left = self.styles.checked_sub(bytes);
        self.styles = left.unwrap_or(self.styles);
        left.is_some()
    }
}

/// Takes what this text makes from what is left. A text that is too much leaves nothing for others to make.
pub fn too_much(html: &str, growth: &mut Growth) -> bool {
    let name = QualName::new(None, ns!(html), local_name!("div"));
    let mut parser = parse_fragment(Tree::default(), ParseOpts::default(), name, vec![], false);
    // No tag has fewer than 3 bytes, and no attribute fewer than 2.
    let honest = html.len() / 2;
    // Ordinary text has a few such characters in each line.
    let ordinary = html.len().saturating_mul(100);
    let mut rest = html;
    while !rest.is_empty() {
        let (now, later) = rest.split_at(rest.ceil_char_boundary(STEP));
        parser.process(StrTendril::from(now));
        let tree = &parser.tokenizer.sink.sink;
        let nodes = tree.nodes.borrow();
        // Without taking from the other texts, which can still be shown as they are.
        let many = nodes.len() + tree.attributes.get() > growth.nodes || tree.signs.get() > growth.signs;
        if many || tree.deepest() > DEEPEST {
            return true;
        }
        if nodes.len() + tree.attributes.get() > honest + growth.repeated
            || tree.bytes.get() > html.len() + growth.bytes
            || tree.reread.get() > growth.reread.saturating_add(ordinary)
        {
            *growth = Growth {
                repeated: 0,
                bytes: 0,
                reread: 0,
                ..*growth
            };
            return true;
        }
        rest = later;
    }
    let tree = &parser.tokenizer.sink.sink;
    let made = tree.nodes.borrow().len() + tree.attributes.get();
    // An empty text is never looked at above, and can still have a few nodes.
    growth.repeated = growth.repeated.saturating_sub(made.saturating_sub(honest));
    growth.bytes -= tree.bytes.get().saturating_sub(html.len());
    growth.reread -= tree.reread.get().saturating_sub(ordinary);
    growth.nodes = growth.nodes.saturating_sub(made);
    growth.signs = growth.signs.saturating_sub(tree.signs.get());
    false
}

/// The tree of a message, with only what says how deep it is. A node is known by its number.
#[derive(Default)]
struct Tree {
    nodes: RefCell<Vec<Node>>,
    /// The parent of each group of children. All children of a node can move to another one at once.
    groups: RefCell<Vec<usize>>,
    /// The most levels that a node had when it was added.
    levels: Cell<usize>,
    attributes: Cell<usize>,
    /// The bytes of all attributes.
    bytes: Cell<usize>,
    /// The text that is still growing in each group of children: at its end, and before a table that text is moved out of.
    texts: RefCell<HashMap<usize, [Size; 2]>>,
    /// For each text, its length times how many of its characters are written in another way.
    reread: Cell<usize>,
    /// How many such characters there are.
    signs: Cell<usize>,
}

#[derive(Clone, Copy, Default)]
struct Size {
    length: usize,
    special: usize,
}

impl Size {
    fn of(text: &str) -> Size {
        let special = text.bytes().filter(|b| matches!(b, b'&' | b'<' | b'>' | b'"' | 0xc2));
        Size {
            length: text.len(),
            special: special.count(),
        }
    }

    fn cost(self) -> usize {
        self.length.saturating_mul(self.special)
    }
}

const AT_THE_END: usize = 0;
const BEFORE_A_TABLE: usize = 1;

struct Node {
    name: QualName,
    /// The group of its children.
    children: usize,
    /// The group that it is in.
    inside: Option<usize>,
    level: usize,
    /// What a `template` holds is not among its children.
    template: Option<usize>,
    holds_html: bool,
}

impl Tree {
    fn add(&self, name: QualName) -> usize {
        let (mut nodes, mut groups) = (self.nodes.borrow_mut(), self.groups.borrow_mut());
        groups.push(nodes.len());
        nodes.push(Node {
            name,
            children: groups.len() - 1,
            inside: None,
            level: 0,
            template: None,
            holds_html: false,
        });
        nodes.len() - 1
    }

    fn put(&self, node: usize, group: usize) {
        let mut nodes = self.nodes.borrow_mut();
        let level = nodes[self.groups.borrow()[group]].level + 1;
        (nodes[node].inside, nodes[node].level) = (Some(group), level);
        self.levels.set(self.levels.get().max(level));
    }

    /// Text that joins the one before it, if no tag is between them.
    fn write(&self, parent: usize, place: usize, text: &str) {
        let nodes = self.nodes.borrow();
        // This is left out later.
        if matches!(&*nodes[parent].name.local, "style" | "script" | "title") {
            return;
        }
        let mut texts = self.texts.borrow_mut();
        let size = &mut texts.entry(nodes[parent].children).or_default()[place];
        let (before, more) = (size.cost(), Size::of(text));
        size.length += more.length;
        size.special += more.special;
        self.reread.set(self.reread.get().saturating_add(size.cost() - before));
        self.signs.set(self.signs.get() + more.special);
    }

    /// What comes after this tag is another text.
    fn split(&self, group: usize, place: usize) {
        if let Some(texts) = self.texts.borrow_mut().get_mut(&group) {
            let text = mem::take(&mut texts[place]);
            if place == AT_THE_END {
                texts[BEFORE_A_TABLE] = text;
            }
        }
    }

    fn add_child(&self, parent: usize, child: usize, place: usize) {
        let (group, template) = {
            let nodes = self.nodes.borrow();
            (nodes[parent].children, nodes[child].template)
        };
        self.split(group, place);
        self.put(child, group);
        if let Some(template) = template {
            let group = self.nodes.borrow()[child].children;
            self.put(template, group);
        }
    }

    fn deepest(&self) -> usize {
        let (nodes, groups) = (self.nodes.borrow(), self.groups.borrow());
        // A node that moves with its parent keeps its old level, so the newest one is counted again.
        let up = |node: &usize| nodes[*node].inside.map(|group| groups[group]);
        let last = std::iter::successors(nodes.len().checked_sub(1), up);
        self.levels.get().max(last.take(2 * DEEPEST).count())
    }
}

#[derive(Debug)]
struct Name(QualName);

impl ElemName for Name {
    fn ns(&self) -> &Namespace {
        &self.0.ns
    }

    fn local_name(&self) -> &LocalName {
        &self.0.local
    }
}

fn nameless() -> QualName {
    QualName::new(None, ns!(), local_name!(""))
}

impl TreeSink for Tree {
    type Handle = usize;
    type Output = ();
    type ElemName<'a> = Name;

    fn finish(self) {}

    fn parse_error(&self, _: Cow<'static, str>) {}

    fn get_document(&self) -> usize {
        // The first node is the one that the message is read in.
        if self.nodes.borrow().is_empty() {
            self.add(nameless());
        }
        0
    }

    fn elem_name<'a>(&'a self, node: &'a usize) -> Name {
        Name(self.nodes.borrow()[*node].name.clone())
    }

    fn create_element(&self, name: QualName, attributes: Vec<Attribute>, flags: ElementFlags) -> usize {
        let bytes: usize = attributes.iter().map(|attribute| attribute.value.len()).sum();
        self.bytes.set(self.bytes.get() + bytes);
        self.attributes.set(self.attributes.get() + attributes.len());
        let costs = attributes
            .iter()
            .map(|attribute| match Size::of(&attribute.value).cost() {
                cost if cost > MOST_REREAD_IN_ONE => usize::MAX,
                cost => cost,
            });
        self.reread.set(costs.fold(self.reread.get(), usize::saturating_add));
        let node = self.add(name);
        let template = flags.template.then(|| self.add(nameless()));
        let mut nodes = self.nodes.borrow_mut();
        nodes[node].template = template;
        nodes[node].holds_html = flags.mathml_annotation_xml_integration_point;
        node
    }

    fn create_comment(&self, _: StrTendril) -> usize {
        self.add(nameless())
    }

    fn create_pi(&self, _: StrTendril, _: StrTendril) -> usize {
        self.add(nameless())
    }

    fn append(&self, parent: &usize, child: NodeOrText<usize>) {
        match child {
            NodeOrText::AppendNode(child) => self.add_child(*parent, child, AT_THE_END),
            NodeOrText::AppendText(text) => self.write(*parent, AT_THE_END, &text),
        }
    }

    fn append_based_on_parent_node(&self, element: &usize, before: &usize, child: NodeOrText<usize>) {
        let has_parent = self.nodes.borrow()[*element].inside.is_some();
        if has_parent {
            self.append_before_sibling(element, child);
        } else {
            self.append(before, child);
        }
    }

    fn append_doctype_to_document(&self, _: StrTendril, _: StrTendril, _: StrTendril) {}

    fn get_template_contents(&self, node: &usize) -> usize {
        self.nodes.borrow()[*node].template.unwrap_or(*node)
    }

    fn same_node(&self, one: &usize, other: &usize) -> bool {
        one == other
    }

    fn set_quirks_mode(&self, _: QuirksMode) {}

    fn append_before_sibling(&self, sibling: &usize, child: NodeOrText<usize>) {
        let group = self.nodes.borrow()[*sibling].inside;
        if let Some(group) = group {
            let parent = self.groups.borrow()[group];
            match child {
                NodeOrText::AppendNode(child) => self.add_child(parent, child, BEFORE_A_TABLE),
                NodeOrText::AppendText(text) => self.write(parent, BEFORE_A_TABLE, &text),
            }
        }
    }

    fn add_attrs_if_missing(&self, _: &usize, _: Vec<Attribute>) {}

    fn remove_from_parent(&self, node: &usize) {
        self.nodes.borrow_mut()[*node].inside = None;
    }

    /// The new parent is always one without children.
    fn reparent_children(&self, node: &usize, parent: &usize) {
        let mut nodes = self.nodes.borrow_mut();
        let mut groups = self.groups.borrow_mut();
        let (from, to) = (nodes[*node].children, nodes[*parent].children);
        (groups[from], groups[to]) = (*parent, *node);
        (nodes[*node].children, nodes[*parent].children) = (to, from);
    }

    fn is_mathml_annotation_xml_integration_point(&self, node: &usize) -> bool {
        self.nodes.borrow()[*node].holds_html
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_message_that_grows_is_too_much() {
        let many: String = (0..100).fold("<p>".into(), |all, n| format!("{all}<b title={n}>"));
        for (start, repeat, count) in [
            ("", "<div>", 600),
            ("", "<li><center>", 600),
            ("", "<li><dt><span>", 600),
            ("", "<p><ul>", 600),
            ("", "<option><ul>", 600),
            ("", "<li><td><dir>", 600),
            ("", "<div><table><td></div>", 600),
            ("", "<table><tr><td>", 600),
            ("<svg>", "<col></a>", 600),
            ("<svg>", "<desc><ul>", 600),
            ("", "<template>", 600),
            // The browser makes the first tags again in each paragraph.
            (&many, "<p>x", 20_000),
            (&format!("<p><b title='{}'>", "A".repeat(100_000)), "<p>x", 2000),
        ] {
            let html = format!("{start}{}", repeat.repeat(count));
            assert!(too_much(&html, &mut Growth::default()), "{repeat}");
        }
        for (start, repeat, count) in [
            ("", "<div>x</div>", 100_000),
            ("", "<p>x", 100_000),
            ("<ul>", "<li>x", 100_000),
            ("<table>", "<tr><td>x", 50_000),
            // A cell ends what is open in it.
            (
                "<table>",
                "<tr><td><font face=arial>x</td><td><font face=arial>y</td></tr>",
                20_000,
            ),
            ("", "<b><p>x</b></p>", 400),
            ("", "<input>", 100_000),
        ] {
            let html = format!("{start}{}", repeat.repeat(count));
            assert!(!too_much(&html, &mut Growth::default()), "{repeat}");
        }
    }

    #[test]
    fn very_many_tags_are_too_much_without_taking_from_other_texts() {
        let mut growth = Growth::default();
        assert!(too_much(&"<b>x</b>".repeat(MOST_NODES + 10), &mut growth));
        assert!(!too_much("<p>x</p>", &mut growth));
        // All texts together count.
        let half = "<br>".repeat(MOST_NODES / 2 + 10);
        assert!(!too_much(&half, &mut growth));
        assert!(too_much(&half, &mut growth));
    }

    #[test]
    fn an_empty_text_after_one_that_is_too_much_is_fine() {
        let mut growth = Growth {
            repeated: 0,
            bytes: 0,
            reread: 0,
            nodes: 0,
            signs: 0,
            styles: 0,
        };
        assert!(!too_much("", &mut growth));
    }

    #[test]
    fn a_part_that_moves_is_counted_where_it_is() {
        let tree = Tree::default();
        let chain = |count: usize| {
            let nodes: Vec<usize> = (0..count).map(|_| tree.add(nameless())).collect();
            nodes
                .windows(2)
                .for_each(|two| tree.append(&two[0], NodeOrText::AppendNode(two[1])));
            (nodes[0], nodes[count - 1])
        };
        let (first, second) = (chain(400), chain(400));
        assert!(tree.deepest() <= DEEPEST);
        tree.append(&first.1, NodeOrText::AppendNode(second.0));
        let last = tree.add(nameless());
        tree.append(&second.1, NodeOrText::AppendNode(last));
        assert!(tree.deepest() > DEEPEST);
    }
}
