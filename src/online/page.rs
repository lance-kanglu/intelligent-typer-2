//! 汉语国学页面的解析。
//!
//! 选择器与文本口径移植自 hanyu-explanation 的 `src/parser.js` 与
//! `src/selectors.js` (ISC)；这里只保留本项目用得到的两条链路：
//! 单字页取「拼音 + 基本解释」，词语页取「拼音 + 词语解释」。
//! 例句、英文、引证等 `extra` 内容一律不取。

use anyhow::{Result, anyhow, bail};

use super::dom::{self, Document, Handle};
use super::{Entry, build_reading};

/// 解析单字页 `<domain>/zidian/zi-<codepoint>`。
pub fn parse_character(html: &str, source_url: &str) -> Result<Entry> {
    let doc = Document::parse(html).map_err(|error| anyhow!("解析汉语国学单字页失败：{error}"))?;
    let main = doc
        .find_by_id("main")
        .ok_or_else(|| anyhow!("单字页缺少 #main"))?;
    let pinyin_box = dom::find(&main, &mut |node| dom::has_class(node, "zi-title"))
        .and_then(|title| dom::first_child_by_class(&title, "pinyin"))
        .ok_or_else(|| anyhow!("单字页缺少拼音区"))?;
    let pinyin = read_pinyin(&pinyin_box);
    let contents = doc
        .find_by_id("details")
        .and_then(|details| dom::first_descendant_by_class(&details, "zi-contents"))
        .ok_or_else(|| anyhow!("单字页缺少解释区"))?;

    let mut readings = parse_character_readings(&contents, &pinyin);
    if readings.is_empty() {
        let first = dom::element_children(&contents)
            .into_iter()
            .find(|node| dom::has_class(node, "zi-content"));
        if let Some(first) = first
            && let Some(basic) = dom::first_child_by_class(&first, "zi-basic-explain")
        {
            let meanings = parse_character_explanation(&basic);
            if !meanings.is_empty() {
                readings.push(build_reading(
                    pinyin.first().map(String::as_str).unwrap_or(""),
                    &meanings,
                ));
            }
        }
    }

    if pinyin.is_empty() || readings.is_empty() {
        bail!("页面结构已变化，未能解析出汉字拼音或基本解释");
    }
    Ok(Entry {
        readings,
        source_url: Some(source_url.to_string()),
    })
}

/// 解析词语页 `<domain>/cidian/ci-<hash>`。
pub fn parse_word(html: &str, source_url: &str) -> Result<Entry> {
    let doc = Document::parse(html).map_err(|error| anyhow!("解析汉语国学词语页失败：{error}"))?;
    let pinyin_box = doc
        .find_first_by_class("ci-attrs")
        .and_then(|attrs| {
            dom::element_children(&attrs)
                .into_iter()
                .find(|node| dom::tag_name(node) == Some("p"))
        })
        .ok_or_else(|| anyhow!("词语页缺少拼音区"))?;
    let pinyin = read_pinyin(&pinyin_box);
    let contents = doc
        .find_by_id("ciContent")
        .ok_or_else(|| anyhow!("词语页缺少 #ciContent"))?;

    let mut readings = parse_word_readings(&contents, &pinyin);
    if readings.is_empty()
        && let Some(entries) = dom::find(&contents, &mut |node| dom::has_class(node, "ci-entries"))
    {
        let meanings = parse_word_explanation(&entries);
        if !meanings.is_empty() {
            readings.push(build_reading(
                pinyin.first().map(String::as_str).unwrap_or(""),
                &meanings,
            ));
        }
    }

    if pinyin.is_empty() || readings.is_empty() {
        bail!("页面结构已变化，未能解析出词语拼音或解释");
    }
    Ok(Entry {
        readings,
        source_url: Some(source_url.to_string()),
    })
}

fn parse_character_readings(contents: &Handle, pinyin: &[String]) -> Vec<super::Reading> {
    let mut readings = Vec::new();
    for (index, group) in dom::element_children(contents).into_iter().enumerate() {
        if !dom::has_class(&group, "zi-content") {
            continue;
        }
        let Some(basic) = dom::first_child_by_class(&group, "zi-basic-explain") else {
            continue;
        };
        let heading = dom::element_children(&group)
            .into_iter()
            .find(|node| dom::has_class(node, "zi-heading") && dom::has_class(node, "main"));
        let reading_pinyin = heading
            .as_ref()
            .and_then(|heading| dom::first_descendant_by_tag_and_class(heading, "em", "py"))
            .map(|node| dom::clean_inline(&dom::text(&node)))
            .filter(|value| !value.is_empty())
            .or_else(|| pinyin.get(index).cloned())
            .unwrap_or_default();
        let meanings = parse_character_explanation(&basic);
        if !meanings.is_empty() {
            readings.push(build_reading(&reading_pinyin, &meanings));
        }
    }
    readings
}

fn parse_character_explanation(container: &Handle) -> Vec<(String, String)> {
    let mut items = Vec::new();
    for paragraph in dom::find_all(container, &mut |node| {
        dom::tag_name(node) == Some("p") && dom::has_class(node, "explain")
    }) {
        let marker = dom::first_descendant_by_class(&paragraph, "no")
            .map(|node| dom::clean_inline(&dom::text(&node)))
            .unwrap_or_default();
        let text = dom::text_without(&paragraph, &["no", "eg"], &[]);
        if !text.is_empty() {
            items.push((marker, text));
        }
    }
    if items.is_empty() {
        let fallback = dom::text(container);
        if !fallback.is_empty() {
            items.push((String::new(), fallback));
        }
    }
    items
}

fn parse_word_readings(contents: &Handle, pinyin: &[String]) -> Vec<super::Reading> {
    let mut readings = Vec::new();
    let children = dom::element_children(contents);
    for (index, child) in children.iter().enumerate() {
        // 「词语解释」之后的第一条分隔线就是「国语辞典」，到这里停止。
        if dom::has_class(child, "title-line-cross") && !readings.is_empty() {
            break;
        }
        if dom::tag_name(child) != Some("h3") {
            continue;
        }
        let Some(entries) = children.get(index + 1) else {
            continue;
        };
        if !dom::has_class(entries, "ci-entries") {
            continue;
        }
        let reading_pinyin = dom::first_descendant_by_tag_and_class(child, "span", "pinyin")
            .map(|node| dom::clean_inline(&dom::text(&node)))
            .filter(|value| !value.is_empty())
            .or_else(|| pinyin.first().cloned())
            .unwrap_or_default();
        let meanings = parse_word_explanation(entries);
        if !meanings.is_empty() {
            readings.push(build_reading(&reading_pinyin, &meanings));
        }
    }
    readings
}

fn parse_word_explanation(container: &Handle) -> Vec<(String, String)> {
    let mut items = Vec::new();
    for paragraph in dom::find_all(container, &mut |node| dom::tag_name(node) == Some("p")) {
        // 例句、英文、引证都在 extra 里，不进「释」。
        if dom::has_class(&paragraph, "extra") {
            continue;
        }
        if dom::has_class(&paragraph, "explain") {
            let marker = dom::first_descendant_by_class(&paragraph, "no")
                .map(|node| dom::clean_inline(&dom::text(&node)))
                .unwrap_or_default();
            let text = dom::text_without(&paragraph, &["no"], &[]);
            if !text.is_empty() {
                items.push((marker, text));
            }
        } else {
            let text = dom::text(&paragraph);
            if !text.is_empty() {
                items.push((String::new(), text));
            }
        }
    }
    if items.is_empty() {
        let fallback = dom::text(container);
        if !fallback.is_empty() {
            items.push((String::new(), fallback));
        }
    }
    items
}

fn read_pinyin(container: &Handle) -> Vec<String> {
    let mut syllables: Vec<String> = dom::find_all(container, &mut |node| {
        dom::tag_name(node) == Some("em") && dom::has_class(node, "py")
    })
    .into_iter()
    .map(|node| dom::clean_inline(&dom::text(&node)))
    .filter(|value| !value.is_empty())
    .collect();
    unique(&mut syllables);
    if !syllables.is_empty() {
        return syllables;
    }

    let fallback = dom::text_without(container, &["zy", "zhuyin"], &["label"]);
    if fallback.is_empty() {
        Vec::new()
    } else {
        vec![fallback]
    }
}

fn unique(values: &mut Vec<String>) {
    let mut seen = std::collections::HashSet::new();
    values.retain(|value| seen.insert(value.clone()));
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHARACTER_HTML: &str = r#"
<html><body>
<div id="main"><div class="col main-content">
  <div class="card pb-3"><div class="zi-header mb-3"><div class="zi-title">
    <div class="zi-title-main"><h2>好</h2></div>
    <div class="pinyin"><p>
      <span class="voice"><em class="py">hǎo</em><em class="zy">ㄏㄠˇ</em></span>
      <span class="voice"><em class="py">hào</em><em class="zy">ㄏㄠˋ</em></span>
    </p></div>
  </div></div></div>
  <div id="details"><div class="zi-contents">
    <div class="zi-content">
      <div class="zi-heading main"><h3>好</h3><em class="py">hǎo</em><em class="zy">ㄏㄠˇ</em></div>
      <div class="zi-basic-explain">
        <p class="explain"><span class="no">①</span><span class="text">优点多或使人满意的，与“坏”相对。</span><span class="eg"><label>例如</label>～人。</span></p>
        <p class="explain"><span class="no">②</span><span class="text">容易。</span><span class="eg"><label>例如</label>～办。</span></p>
      </div>
    </div>
    <div class="zi-content">
      <div class="zi-heading main"><h3>好</h3><em class="py">hào</em><em class="zy">ㄏㄠˋ</em></div>
      <div class="zi-basic-explain">
        <p class="explain"><span class="no">①</span><span class="text">喜爱，与“恶”相对。</span></p>
      </div>
    </div>
  </div></div>
</div></div>
</body></html>
"#;

    const WORD_HTML: &str = r#"
<html><body>
<div class="ci-attrs mb-3"><p><label>拼音</label><span class="voice">xǐ huān</span></p></div>
<div id="ciContent">
  <div class="title-line-cross"><h3>词语解释</h3></div>
  <h3>喜欢<span class="pinyin">xǐ huan</span></h3>
  <div class="ci-entries">
    <p class="explain"><span class="no">1.</span><mark>喜爱</mark>。</p>
    <p class="extra"><span class="tag">例如</span><span class="content">喜欢几种蔬菜。</span></p>
    <p class="explain"><span class="no">2.</span>愉快；高兴。</p>
    <p class="extra last"><span class="tag">英文</span><span class="content">like; love;</span></p>
    <p class="explain"><span class="no">3.</span>甲 • 乙</p>
  </div>
  <div class="title-line-cross"><h3>国语辞典</h3></div>
  <h3>喜欢<span class="pinyin">xǐ huān</span></h3>
  <div class="ci-entries"><p class="explain"><span class="no">1.</span>快乐、高兴。</p></div>
</div>
</body></html>
"#;

    #[test]
    fn parses_character_pinyin_and_basic_explanations() {
        let entry = parse_character(CHARACTER_HTML, "https://example.com/zi-22909").unwrap();
        assert_eq!(
            entry.readings,
            vec![
                crate::online::Reading {
                    pinyin: "hǎo".into(),
                    explanation: "① 优点多或使人满意的，与「坏」相对。 ② 容易。".into(),
                },
                crate::online::Reading {
                    pinyin: "hào".into(),
                    explanation: "① 喜爱，与「恶」相对。".into(),
                },
            ]
        );
        assert_eq!(
            entry.source_url.as_deref(),
            Some("https://example.com/zi-22909")
        );
    }

    #[test]
    fn parses_word_explanations_without_examples_or_guoyu_section() {
        let entry = parse_word(WORD_HTML, "https://example.com/cidian/ci-1c1b646e72").unwrap();
        assert_eq!(entry.readings.len(), 1);
        assert_eq!(entry.readings[0].pinyin, "xǐ huan");
        assert_eq!(
            entry.readings[0].explanation,
            "① 喜爱。② 愉快；高兴。③ 甲 · 乙"
        );
        assert_eq!(
            entry.source_url.as_deref(),
            Some("https://example.com/cidian/ci-1c1b646e72")
        );
    }
}
