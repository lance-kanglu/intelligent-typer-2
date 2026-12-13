//! 在线解释用的最小 DOM 工具。
//!
//! 只需要「按 id / class / 标签找节点」与「取文本」这几件事，所以不引入
//! CSS 选择器引擎：`html5ever` 负责容错解析，`markup5ever_rcdom` 提供树。

use std::io::Cursor;

use html5ever::tendril::TendrilSink;
use html5ever::{ParseOpts, parse_document};
use markup5ever_rcdom::{NodeData, RcDom};

pub use markup5ever_rcdom::Handle;

/// 遍历允许的最大树深。正常页面远小于这个值，超过就按「页面结构异常」处理 ——
/// 递归遍历在 2 MiB 栈的后台线程上几十层就可能栈溢出。
const MAX_DEPTH: usize = 64;
/// 遍历允许的最大节点数：百万级节点的页面既不该解析，也不该遍历。
const MAX_NODES: usize = 200_000;

/// 解析或结构校验失败。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// HTML 解析器本身报错。
    Html,
    /// 嵌套超过 [`MAX_DEPTH`] 层。
    TooDeep,
    /// 节点数超过 [`MAX_NODES`]。
    TooManyNodes,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::Html => write!(f, "HTML 解析失败"),
            ParseError::TooDeep => {
                write!(f, "页面结构异常：嵌套超过 {MAX_DEPTH} 层")
            }
            ParseError::TooManyNodes => {
                write!(f, "页面结构异常：节点超过 {MAX_NODES} 个")
            }
        }
    }
}

impl std::error::Error for ParseError {}

pub struct Document {
    root: Handle,
}

impl Document {
    /// 解析 HTML 并检查树深与节点数：超限时返回 [`ParseError`]，而不是让后续
    /// 遍历在深层递归里栈溢出。
    pub fn parse(html: &str) -> Result<Self, ParseError> {
        let mut cursor = Cursor::new(html.as_bytes());
        let dom = parse_document(RcDom::default(), ParseOpts::default())
            .from_utf8()
            .read_from(&mut cursor)
            .map_err(|_| ParseError::Html)?;
        check_limits(&dom.document)?;
        Ok(Self { root: dom.document })
    }

    pub fn root(&self) -> &Handle {
        &self.root
    }

    pub fn find_by_id(&self, id: &str) -> Option<Handle> {
        find(&self.root, &mut |node| {
            attr(node, "id").as_deref() == Some(id)
        })
    }

    pub fn find_first_by_class(&self, class: &str) -> Option<Handle> {
        find(&self.root, &mut |node| has_class(node, class))
    }

    /// 找 `id` 所在的 `<section>`：id 可能挂在这一节自己身上，也可能挂在它的
    /// 标题 (`h2`) 上。两种写法站点都在用，调用方不必区分。
    pub fn find_section_by_id(&self, id: &str) -> Option<Handle> {
        let node = self.find_by_id(id)?;
        if tag_name(&node) == Some("section") {
            return Some(node);
        }
        ancestor(&node, &mut |node| tag_name(node) == Some("section"))
    }
}

/// 父节点。rcdom 只存父节点的弱引用，这里取出来用完就放回去。
pub fn parent(node: &Handle) -> Option<Handle> {
    let weak = node.parent.take()?;
    let parent = weak.upgrade();
    node.parent.set(Some(weak));
    parent
}

/// 从 `node` 往上找第一个满足条件的祖先 (不含 `node` 自己)。
pub fn ancestor<F>(node: &Handle, pred: &mut F) -> Option<Handle>
where
    F: FnMut(&Handle) -> bool,
{
    let mut current = parent(node);
    while let Some(node) = current {
        if pred(&node) {
            return Some(node);
        }
        current = parent(&node);
    }
    None
}

/// 检查树深与节点数。解析出来的树已经占着内存，这一步至少保证后续遍历
/// (以及渲染线程) 不会被恶意嵌套拖垮。
fn check_limits(root: &Handle) -> Result<(), ParseError> {
    check_limits_with(root, MAX_DEPTH, MAX_NODES)
}

fn check_limits_with(root: &Handle, max_depth: usize, max_nodes: usize) -> Result<(), ParseError> {
    let mut stack = vec![(root.clone(), 0usize)];
    let mut visited = 0usize;
    while let Some((node, depth)) = stack.pop() {
        visited += 1;
        if visited > max_nodes {
            return Err(ParseError::TooManyNodes);
        }
        if depth > max_depth {
            return Err(ParseError::TooDeep);
        }
        let children = node.children.borrow();
        for child in children.iter() {
            stack.push((child.clone(), depth + 1));
        }
    }
    Ok(())
}

/// 深度优先找第一个满足条件的节点 (包含 `root` 自身)。
///
/// 用显式栈而不是递归：深层嵌套的页面即使过了 [`Document::parse`] 的校验，
/// 也不该再赌一次调用栈的余量。
pub fn find<F>(root: &Handle, pred: &mut F) -> Option<Handle>
where
    F: FnMut(&Handle) -> bool,
{
    let mut stack = vec![(root.clone(), 0usize)];
    let mut visited = 0usize;
    while let Some((node, depth)) = stack.pop() {
        visited += 1;
        if visited > MAX_NODES {
            return None;
        }
        if pred(&node) {
            return Some(node);
        }
        if depth >= MAX_DEPTH {
            continue;
        }
        // 反过来压栈，弹出时才是文档顺序 (先左后右)。
        for child in element_children(&node).into_iter().rev() {
            stack.push((child, depth + 1));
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
    let mut stack = vec![(root.clone(), 0usize)];
    let mut visited = 0usize;
    while let Some((node, depth)) = stack.pop() {
        visited += 1;
        if visited > MAX_NODES {
            out.clear();
            return;
        }
        if pred(&node) {
            out.push(node.clone());
        }
        if depth >= MAX_DEPTH {
            continue;
        }
        for child in element_children(&node).into_iter().rev() {
            stack.push((child, depth + 1));
        }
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

pub fn first_descendant_by_class(node: &Handle, class: &str) -> Option<Handle> {
    find(node, &mut |child| has_class(child, class))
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

fn collect_text(root: &Handle, skip_classes: &[&str], skip_tags: &[&str], out: &mut String) {
    let mut stack = vec![(root.clone(), 0usize)];
    let mut visited = 0usize;
    while let Some((node, depth)) = stack.pop() {
        visited += 1;
        if visited > MAX_NODES {
            return;
        }
        match &node.data {
            NodeData::Text { contents } => out.push_str(&contents.borrow()),
            NodeData::Element { name, .. } => {
                let tag = name.local.as_ref();
                if tag == "script" || tag == "style" || tag == "template" {
                    continue;
                }
                if skip_tags.contains(&tag) {
                    continue;
                }
                if skip_classes.iter().any(|class| has_class(&node, class)) {
                    continue;
                }
                if tag == "br" {
                    out.push('\n');
                    continue;
                }
                if depth >= MAX_DEPTH {
                    continue;
                }
                for child in node.children.borrow().iter().rev() {
                    stack.push((child.clone(), depth + 1));
                }
            }
            _ => {}
        }
    }
}

/// 接近浏览器 `innerText` 的规整：统一换行与 NBSP，去掉行首尾空白，
/// 空行只保留一个。
///
/// 词条正文里偶尔混着 `_x000D_` / `_x000A_` 这类字面量转义 (站点数据里带出来的
/// 回车换行)，它们不是正文，先还原再按行处理。
fn normalize_text(value: &str) -> String {
    let value = value
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\u{a0}', " ")
        .replace("_x000A_", "\n")
        .replace("_x000D_", "");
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(html: &str) -> Document {
        Document::parse(html).expect("小页面应能解析")
    }

    /// 深层嵌套的假页面要在遍历之前就被挡下，返回错误而不是栈溢出。
    #[test]
    fn deeply_nested_pages_are_rejected() {
        let depth = MAX_DEPTH + 1;
        let html = format!(
            "<html><body>{}{}</body></html>",
            "<div>".repeat(depth),
            "</div>".repeat(depth)
        );
        let error = match Document::parse(&html) {
            Err(error) => error,
            Ok(_) => panic!("超深嵌套要报错"),
        };
        assert_eq!(error, ParseError::TooDeep);
        assert!(error.to_string().contains("页面结构异常"), "{error}");
    }

    /// 节点数上限与深度上限各自独立生效。
    #[test]
    fn tree_limits_are_enforced() {
        let doc = parse("<html><body><div><span>甲</span></div></body></html>");
        assert_eq!(
            check_limits_with(&doc.root, 64, 3),
            Err(ParseError::TooManyNodes)
        );
        assert_eq!(
            check_limits_with(&doc.root, 1, 100),
            Err(ParseError::TooDeep)
        );
        assert!(check_limits_with(&doc.root, 64, 100).is_ok());
    }

    /// 显式栈遍历仍然按文档顺序访问，`<br>` 与跳过子树的口径不变。
    #[test]
    fn traversal_keeps_document_order_and_skips_subtrees() {
        let doc = parse(
            "<html><body><div class=\"a\">甲<br>乙<span class=\"skip\">忽略</span>丙</div></body></html>",
        );
        let div = find(&doc.root, &mut |node| has_class(node, "a")).expect("找到 div");
        assert_eq!(text_without(&div, &["skip"], &[]), "甲\n乙丙");
        let spans = find_all(&doc.root, &mut |node| tag_name(node) == Some("span"));
        assert_eq!(spans.len(), 1);
        assert_eq!(text(&spans[0]), "忽略");
    }
}
