//! 汉语国学页面的解析。
//!
//! 站点在 2025 年底改版：单字页与词语页都换成了 `hygx-zd-*` / `hygx-cd__*`
//! 这套类名，旧的 `#main`、`#details`、`#ciContent` 已经不存在。这里仍然只保留
//! 本项目用得到的两条链路：单字页取「拼音 + 基本解释」，词语页取「拼音 + 词语
//! 解释」；例句、英文、书证等 extra 内容一律不取。
//!
//! 词语查询现在要两步：先查搜索结果页，找到完全同名的词条链接，再进详情页。

use anyhow::{Result, anyhow, bail};

use super::dom::{self, Document, Handle};
use super::{Entry, build_reading};

/// 解析单字页 `<domain>/zidian/zi-<codepoint>`。
pub fn parse_character(html: &str, source_url: &str) -> Result<Entry> {
    let doc = Document::parse(html).map_err(|error| anyhow!("解析汉语国学单字页失败：{error}"))?;
    // 改版后的单字页一定有字形信息区；没有就说明站点又换了结构。
    if doc.find_first_by_class("hygx-zd-main-py").is_none()
        && doc.find_by_id("zd-basic-info").is_none()
    {
        bail!("单字页结构已变化：找不到字形与基本信息区");
    }
    let pinyin = doc
        .find_first_by_class("hygx-zd-main-py")
        .map(|container| read_pinyin(&container))
        .unwrap_or_default();

    let mut readings = Vec::new();
    if let Some(section) = doc.find_section_by_id("zd-basic-explain") {
        // 有这一节却连一个读音条目都没有，多半是选择器失效，必须报错。
        if dom::find(&section, &mut |node| has_entry_class(node)).is_none() {
            bail!("单字页结构已变化：基本解释区没有读音条目");
        }
        readings = parse_character_readings(&section, &pinyin);
    }
    // 兼容汉字一类的条目既没有读音也没有释义，按「未收录」处理，不算解析失败。
    Ok(Entry {
        readings,
        source_url: Some(source_url.to_string()),
    })
}

/// 解析词语页 `<domain>/cidian/ci-<hash>`。
pub fn parse_word(html: &str, source_url: &str) -> Result<Entry> {
    let doc = Document::parse(html).map_err(|error| anyhow!("解析汉语国学词语页失败：{error}"))?;
    if doc.find_first_by_class("hygx-cd__wordhead").is_none()
        && doc.find_first_by_class("word-pronunciation").is_none()
        && doc.find_first_by_class("entry-title").is_none()
    {
        bail!("词语页结构已变化：找不到词条头部");
    }
    let fallback_pinyin = doc
        .find_first_by_class("word-pronunciation")
        .map(|node| dom::clean_inline(&dom::text_without(&node, &["word-pronunciation-play"], &[])))
        .unwrap_or_default();

    let mut readings = Vec::new();
    // 先取「基本解释」；只有「国语辞典」的词条 (如「饕餮」) 退回后者。
    for id in ["cidian-readings", "cidian-guoyucidian"] {
        let Some(section) = doc.find_section_by_id(id) else {
            continue;
        };
        if dom::find(&section, &mut |node| dom::has_class(node, "entry")).is_none() {
            bail!("词语页结构已变化：{id} 解释区没有释义条目");
        }
        readings = parse_word_readings(&section, &fallback_pinyin);
        if !readings.is_empty() {
            break;
        }
    }
    Ok(Entry {
        readings,
        source_url: Some(source_url.to_string()),
    })
}

/// 从搜索结果页里找出与查询词完全同名的词条链接，返回站内路径。
pub fn find_word_link(html: &str, query: &str) -> Result<Option<String>> {
    let doc =
        Document::parse(html).map_err(|error| anyhow!("解析汉语国学搜索结果失败：{error}"))?;
    for link in dom::find_all(doc.root(), &mut |node| dom::tag_name(node) == Some("a")) {
        let Some(href) = dom::attr(&link, "href") else {
            continue;
        };
        if !href.starts_with("/cidian/ci-") {
            continue;
        }
        let Some(word) = dom::first_descendant_by_class(&link, "word") else {
            continue;
        };
        if dom::clean_inline(&dom::text(&word)) == query {
            return Ok(Some(href));
        }
    }
    Ok(None)
}

fn has_entry_class(node: &Handle) -> bool {
    dom::tag_name(node) == Some("section") && dom::has_class(node, "hygx-zd-entry")
}

fn parse_character_readings(section: &Handle, page_pinyin: &[String]) -> Vec<super::Reading> {
    let mut readings = Vec::new();
    for (index, entry) in dom::find_all(section, &mut has_entry_class)
        .into_iter()
        .enumerate()
    {
        let pinyin = dom::first_descendant_by_class(&entry, "hygx-zd-py-text")
            .map(|node| dom::clean_inline(&dom::text(&node)))
            .filter(|value| !value.is_empty())
            .or_else(|| page_pinyin.get(index).cloned())
            .unwrap_or_default();
        let meanings = parse_character_meanings(&entry);
        if !meanings.is_empty() {
            readings.push(build_reading(&pinyin, &meanings));
        }
    }
    readings
}

/// 一个读音下的「基本解释」：`ul.hygx-zd-basic > li`。
///
/// 只取 li 里的 `.hygx-zd-def`：用例 (`.hygx-zd-inline-eg`) 与「参考字」的嵌套
/// 解释 (`.hygx-zd-basic-reference`) 都是兄弟节点，不会被带进来。
fn parse_character_meanings(entry: &Handle) -> Vec<(String, String)> {
    let Some(list) = dom::element_children(entry)
        .into_iter()
        .find(|node| dom::tag_name(node) == Some("ul") && dom::has_class(node, "hygx-zd-basic"))
    else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for item in dom::element_children(&list) {
        if dom::tag_name(&item) != Some("li") {
            continue;
        }
        let marker = dom::first_descendant_by_class(&item, "hygx-zd-no")
            .map(|node| dom::clean_inline(&dom::text(&node)))
            .unwrap_or_default();
        let text = character_meaning_text(&item);
        if !text.is_empty() {
            items.push((circled_marker(&marker), text));
        }
    }
    items
}

fn character_meaning_text(item: &Handle) -> String {
    let definition = dom::first_descendant_by_class(item, "hygx-zd-mbd")
        .and_then(|body| dom::first_descendant_by_class(&body, "hygx-zd-def"))
        .map(|node| dom::clean_inline(&dom::text(&node)));
    if let Some(text) = definition.filter(|text| !text.is_empty()) {
        return text;
    }
    // 结构再变时退回整条 li 的文本，只跳过编号、用例与参考字解释。
    dom::clean_inline(&dom::text_without(
        item,
        &["hygx-zd-no", "hygx-zd-inline-eg", "hygx-zd-basic-reference"],
        &[],
    ))
}

fn parse_word_readings(section: &Handle, fallback_pinyin: &str) -> Vec<super::Reading> {
    let mut readings = Vec::new();
    for entry in dom::find_all(section, &mut |node| dom::has_class(node, "entry")) {
        let pinyin = dom::first_descendant_by_class(&entry, "entry-pinyin")
            .map(|node| dom::clean_inline(&dom::text(&node)))
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| fallback_pinyin.to_string());
        let meanings = parse_word_meanings(&entry);
        if !meanings.is_empty() {
            readings.push(build_reading(&pinyin, &meanings));
        }
    }
    readings
}

/// 一个词条下的释义：`ol.senses > li`，只取 `.sense-definition .text`。
///
/// `词性`、`例如` 与 `英文` 分别挂在 `.sense-pos` 与 `.extra` 上，都不进面板。
fn parse_word_meanings(entry: &Handle) -> Vec<(String, String)> {
    let mut items = Vec::new();
    for list in dom::find_all(entry, &mut |node| {
        dom::tag_name(node) == Some("ol") && dom::has_class(node, "senses")
    }) {
        for item in dom::element_children(&list) {
            if dom::tag_name(&item) != Some("li") {
                continue;
            }
            let marker = dom::first_descendant_by_class(&item, "number")
                .map(|node| dom::clean_inline(&dom::text(&node)))
                .unwrap_or_default();
            let text = dom::first_descendant_by_class(&item, "sense-definition")
                .and_then(|definition| dom::first_descendant_by_class(&definition, "text"))
                .map(|node| dom::clean_inline(&dom::text(&node)))
                .unwrap_or_default();
            if !text.is_empty() {
                items.push((circled_marker(&marker), text));
            }
        }
    }
    if items.is_empty() {
        let fallback = dom::text_without(entry, &["number", "extra", "sense-pos"], &[]);
        if !fallback.is_empty() {
            items.push((String::new(), dom::clean_inline(&fallback)));
        }
    }
    items
}

fn read_pinyin(container: &Handle) -> Vec<String> {
    let mut syllables: Vec<String> = dom::find_all(container, &mut |node| {
        dom::has_class(node, "hygx-zd-py-text")
    })
    .into_iter()
    .map(|node| dom::clean_inline(&dom::text(&node)))
    .filter(|value| !value.is_empty())
    .collect();
    unique(&mut syllables);
    syllables
}

/// 编号统一成带圈数字：`1` / `1.` → `①`；`◎` 只是单条释义的装饰，去掉。
fn circled_marker(marker: &str) -> String {
    let marker = marker.trim().trim_end_matches(['.', '．', '、']);
    if marker.is_empty() || marker == "◎" {
        return String::new();
    }
    match marker.parse::<u32>() {
        Ok(value) => super::circled_number(value)
            .map(String::from)
            .unwrap_or_else(|| marker.to_string()),
        Err(_) => marker.to_string(),
    }
}

fn unique(values: &mut Vec<String>) {
    let mut seen = std::collections::HashSet::new();
    values.retain(|value| seen.insert(value.clone()));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 真机抓下来的页面片段 (2025 年 12 月)：单字「好」、词语「喜欢」、
    /// 只有国语辞典的「饕餮」，以及一张「盼望」的搜索结果页。
    const CHARACTER_HTML: &str = include_str!("fixtures/character.html");
    const WORD_HTML: &str = include_str!("fixtures/word.html");
    const WORD_GUOYU_HTML: &str = include_str!("fixtures/word-guoyu.html");
    const SEARCH_HTML: &str = include_str!("fixtures/search.html");

    #[test]
    fn parses_character_pinyin_and_basic_explanations() {
        let entry = parse_character(CHARACTER_HTML, "https://example.com/zidian/zi-22909").unwrap();
        assert_eq!(
            entry.readings,
            vec![
                crate::online::Reading {
                    pinyin: "hǎo".into(),
                    explanation: "① 优点多或使人满意的，与「坏」相对。 ② 身体康健，疾病消失，生活幸福。 ③ 友爱，和睦。".into(),
                },
                crate::online::Reading {
                    pinyin: "hào".into(),
                    explanation: "① 喜爱，与「恶」相对。 ② 常常，容易 (发生事情)".into(),
                },
            ]
        );
        assert_eq!(
            entry.source_url.as_deref(),
            Some("https://example.com/zidian/zi-22909")
        );
    }

    #[test]
    fn parses_word_explanations_without_examples_or_word_class() {
        let entry = parse_word(WORD_HTML, "https://example.com/cidian/ci-1c1b646e72").unwrap();
        assert_eq!(
            entry.readings,
            vec![crate::online::Reading {
                pinyin: "xǐ huan".into(),
                explanation: "① 对人或事物有好感或感兴趣。 ② 愉快；高兴。".into(),
            }]
        );
        assert_eq!(
            entry.source_url.as_deref(),
            Some("https://example.com/cidian/ci-1c1b646e72")
        );
    }

    /// 没有「基本解释」的词条退回「国语辞典」，顺带清掉正文里的 `_x000D_`。
    #[test]
    fn falls_back_to_the_guoyu_section() {
        let entry = parse_word(WORD_GUOYU_HTML, "https://example.com/cidian/ci-9b245025b").unwrap();
        assert_eq!(
            entry.readings,
            vec![crate::online::Reading {
                pinyin: "tāo tiè".into(),
                explanation: "① 传说中一种凶恶贪食的野兽，古代钟鼎彞器多刻其头形以为饰。 ② 比喻凶恶贪婪的人。 ③ 饕为贪财，餮为贪食。饕餮比喻贪吃的人。".into(),
            }]
        );
    }

    #[test]
    fn finds_only_the_exact_word_in_search_results() {
        assert_eq!(
            find_word_link(SEARCH_HTML, "盼望").unwrap().as_deref(),
            Some("/cidian/ci-18f6f66483")
        );
        assert_eq!(
            find_word_link(SEARCH_HTML, "盼盼").unwrap().as_deref(),
            Some("/cidian/ci-144009d190")
        );
        assert_eq!(find_word_link(SEARCH_HTML, "喜欢").unwrap(), None);
    }

    /// 站点又换结构时，错误信息要指出是哪一块没对上，而不是笼统地说「解析失败」。
    #[test]
    fn reports_the_section_that_no_longer_matches() {
        let error = parse_character("<html><body><p>空白页</p></body></html>", "u")
            .unwrap_err()
            .to_string();
        assert!(error.contains("字形与基本信息区"), "{error}");

        let error = parse_word("<html><body><p>空白页</p></body></html>", "u")
            .unwrap_err()
            .to_string();
        assert!(error.contains("词条头部"), "{error}");
    }

    /// 兼容汉字这类没有读音也没有释义的条目，返回空结果而不是报错。
    #[test]
    fn character_page_without_readings_is_an_empty_entry() {
        let html = r#"<html><body><main><div class="hygx-zd-main-py"></div>
            <section><h2 id=zd-basic-info>基本信息</h2></section></main></body></html>"#;
        let entry = parse_character(html, "https://example.com/zidian/zi-194560").unwrap();
        assert!(entry.readings.is_empty());
    }
}
