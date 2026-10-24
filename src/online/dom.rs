//! 在线解释用的最小 DOM 工具。
//!
//! 只需要「按 id / class / 标签找节点」与「取文本」这几件事，所以不引入
//! CSS 选择器引擎：`html5ever` 负责容错解析，`markup5ever_rcdom` 提供树。

use std::io::Cursor;

use html5ever::tendril::TendrilSink;
use html5ever::{ParseOpts, parse_document};
use markup5ever_rcdom::{NodeData, RcDom};

pub use markup5ever_rcdom::Handle;

pub struct Document {
    root: Handle,
}

impl Document {
    pub fn parse(html: &str) -> Option<Self> {
        let mut cursor = Cursor::new(html.as_bytes());
        let dom = parse_document(RcDom::default(), ParseOpts::default())
            .from_utf8()
            .read_from(&mut cursor)
            .ok()?;
        Some(Self { root: dom.document })
    }

    pub fn find_by_id(&self, id: &str) -> Option<Handle> {
        find(&self.root, &mut |node| {
            attr(node, "id").as_deref() == Some(id)
        })
    }

    pub fn find_first_by_class(&self, class: &str) -> Option<Handle> {
        find(&self.root, &mut |node| has_class(node, class))
    }
}

/// 深度优先找第一个满足条件的节点 (包含 `root` 自身)。
pub fn find<F>(root: &Handle, pred: &mut F) -> Option<Handle>
where
    F: FnMut(&Handle) -> bool,
{
    if pred(root) {
        return Some(root.clone());
    }
    for child in element_children(root) {
        if let Some(found) = find(&child, pred) {
            return Some(found);
        }
    }
    None
}

pub fn find_all<F>(root: &Handle, pred: &mut F) -> Vec<Handle>
where
    F: FnMut(&Handle) -> bool,
{
    let mut out = Vec::new();
    collect_all(root, pred, &mut out);
    out
}
fn collect_all<F>(root: &Handle, pred: &mut F, out: &mut Vec<Handle>)
where
    F: FnMut(&Handle) -> bool,
{
    if pred(root) {
        out.push(root.clone());
    }
    for child in element_children(root) {
        collect_all(&child, pred, out);
    }
}

pub fn element_children(node: &Handle) -> Vec<Handle> {
    node.children
        .borrow()
        .iter()
        .filter(|child| is_element(child))
        .cloned()
        .collect()
}

pub fn first_child_by_class(node: &Handle, class: &str) -> Option<Handle> {
    element_children(node)
        .into_iter()
        .find(|child| has_class(child, class))
}

pub fn first_descendant_by_class(node: &Handle, class: &str) -> Option<Handle> {
    find(node, &mut |child| has_class(child, class))
}

pub fn first_descendant_by_tag_and_class(node: &Handle, tag: &str, class: &str) -> Option<Handle> {
    find(node, &mut |child| {
        tag_name(child) == Some(tag) && has_class(child, class)
    })
}

pub fn has_class(node: &Handle, class: &str) -> bool {
    attr(node, "class")
        .map(|classes| classes.split_whitespace().any(|value| value == class))
        .unwrap_or(false)
}

pub fn tag_name(node: &Handle) -> Option<&str> {
    match &node.data {
        NodeData::Element { name, .. } => Some(name.local.as_ref()),
        _ => None,
    }
}

pub fn attr(node: &Handle, name: &str) -> Option<String> {
    match &node.data {
        NodeData::Element { attrs, .. } => attrs
            .borrow()
            .iter()
            .find_map(|attr| (attr.name.local.as_ref() == name).then(|| attr.value.to_string())),
        _ => None,
    }
}

fn is_element(node: &Handle) -> bool {
    matches!(node.data, NodeData::Element { .. })
}

/// 取节点文本；`<br>` 转换成换行，跳过指定 class 与标签的子树。
pub fn text_without(node: &Handle, skip_classes: &[&str], skip_tags: &[&str]) -> String {
    let mut out = String::new();
    collect_text(node, skip_classes, skip_tags, &mut out);
    normalize_text(&out)
}

pub fn text(node: &Handle) -> String {
    text_without(node, &[], &[])
}

/// 单行文本：换行与连续空白都压成一个空格。
pub fn clean_inline(value: &str) -> String {
    normalize_text(value)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn collect_text(node: &Handle, skip_classes: &[&str], skip_tags: &[&str], out: &mut String) {
    match &node.data {
        NodeData::Text { contents } => out.push_str(&contents.borrow()),
        NodeData::Element { name, .. } => {
            let tag = name.local.as_ref();
            if tag == "script" || tag == "style" || tag == "template" {
                return;
            }
            if skip_tags.contains(&tag) {
                return;
            }
            if skip_classes.iter().any(|class| has_class(node, class)) {
                return;
            }
            if tag == "br" {
                out.push('\n');
                return;
            }
            for child in node.children.borrow().iter() {
                collect_text(child, skip_classes, skip_tags, out);
            }
        }
        _ => {}
    }
}

/// 接近浏览器 `innerText` 的规整：统一换行与 NBSP，去掉行首尾空白，
/// 空行只保留一个。
fn normalize_text(value: &str) -> String {
    let value = value
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\u{a0}', " ");
    let mut lines: Vec<String> = Vec::new();
    for line in value.split('\n') {
        let line = collapse_spaces(line);
        let line = line.trim();
        if !line.is_empty() {
            lines.push(line.to_string());
        } else if lines.last().is_some_and(|last| !last.is_empty()) {
            lines.push(String::new());
        }
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

fn collapse_spaces(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut in_spaces = false;
    for ch in value.chars() {
        if matches!(ch, ' ' | '\t' | '\u{000c}' | '\u{000b}') {
            if !in_spaces {
                out.push(' ');
                in_spaces = true;
            }
        } else {
            out.push(ch);
            in_spaces = false;
        }
    }
    out
}
