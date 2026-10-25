//! 练习文章的模型、统计、导入与磁盘仓库。
//!
//! 每篇文章一份 JSON，存在 `%APPDATA%\intelligent-typer-2\articles\<id>.json`。
//! 「不熟字词」是一篇特殊文章：由跟打过程中打错或打得慢的字词累积而成，删掉之后
//! 只要再出现新的不熟字词就会自动重建。

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::config::Paths;
use crate::rime::decode_text;

pub mod chars;
pub mod scramble;
mod seed;

pub use chars::Composition;
pub use scramble::OrderMode;
pub use seed::SEED_ARTICLES;

/// 「不熟字词」这篇特殊文章的标题。
pub const UNFAMILIAR_TITLE: &str = "不熟字词";

/// 文章来源。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArticleSource {
    Builtin,
    Imported,
    Ai,
    Dict,
    /// 历次不熟字词累积而成。
    Unfamiliar,
}

/// 一篇练习文章。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Article {
    pub id: String,
    pub title: String,
    /// 正文，按 `\n` 分段。
    pub content: String,
    pub source: ArticleSource,
    /// Unix 时间戳 (秒)。
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub modified_at: u64,
    /// 完整打完一次的最佳速度 (字/分)；没有完整打完过就是 `None`。
    #[serde(default)]
    pub best_cpm: Option<f32>,
}

impl Article {
    pub fn new(
        title: impl Into<String>,
        content: impl Into<String>,
        source: ArticleSource,
    ) -> Self {
        let content = normalise_content(&content.into());
        let now = now_secs();
        Self {
            id: String::new(),
            title: title.into(),
            content,
            source,
            created_at: now,
            modified_at: now,
            best_cpm: None,
        }
    }

    pub fn is_unfamiliar(&self) -> bool {
        self.source == ArticleSource::Unfamiliar
    }

    /// 逐行拆分 (去掉行尾空白)，供引擎与渲染使用。
    pub fn lines(&self) -> Vec<String> {
        self.content
            .split('\n')
            .map(|line| line.trim_end().to_string())
            .collect()
    }

    /// 字符数：**空格、换行都算** (文章编辑里的统计口径)。
    pub fn char_count(&self) -> usize {
        self.content.chars().count()
    }

    /// 可打字符数：直接数打字目标流的长度，空格照算。
    ///
    /// 目标流会剔除全部控制字符 (含行内 `\t`)、隐形格式字符并做 NFC 归一，
    /// 所以这里不能再简单剔 `\n` / `\r` —— 否则含制表符或组合字符的文章，
    /// 「字符数」会大于真正要打的字数，进度与字数对不上。
    pub fn char_count_without_newlines(&self) -> usize {
        crate::typing::engine::target_stream(&self.lines())
            .target
            .len()
    }

    /// 字词数：中文记字 (汉字 / 假名 / 谚文各算一个)，西文记词 (连续的字母数字
    /// 算一个词)，空白与标点不算。
    pub fn word_count(&self) -> usize {
        let mut count = 0usize;
        let mut in_word = false;
        for ch in self.content.chars() {
            if crate::rime::analysis::is_han_kana_hangul(ch) {
                count += 1;
                in_word = false;
            } else if ch.is_alphanumeric() {
                if !in_word {
                    count += 1;
                    in_word = true;
                }
            } else if ch == '\'' || ch == '-' {
                // 撇号与连字符是西文单词的一部分：`it's` / `well-known` 算一个词。
            } else {
                in_word = false;
            }
        }
        count
    }

    /// 段数：非空行的行数。
    pub fn paragraph_count(&self) -> usize {
        self.lines().iter().filter(|line| !line.is_empty()).count()
    }

    /// 成分统计 (一级字表 / 二级字表 / 其他汉字，只数汉字)。
    pub fn composition(&self) -> Composition {
        chars::composition(&self.content)
    }

    /// 修改时间的展示写法：`2026-10-21 20:30`。
    pub fn modified_display(&self) -> String {
        format_time(self.modified_at)
    }

    /// 最佳记录的展示写法：`123.4 字/分`，没有记录就是空串 (列表里直接留白)。
    pub fn best_display(&self) -> String {
        match self.best_cpm {
            Some(cpm) if cpm > 0.0 => format!("{cpm:.1} 字/分"),
            _ => String::new(),
        }
    }

    /// 「不熟字词」里以空白分隔的字词。
    pub fn unfamiliar_words(&self) -> Vec<String> {
        self.content
            .split_whitespace()
            .map(str::to_string)
            .collect()
    }
}

/// 打字页「文章信息」的快照：字符数、字词数、段数与成分一次算好。
///
/// 这几项都要扫全篇 (成分还要逐字查字表)，不能每帧重算：20 万次重绘 × 2 万字
/// 就是肉眼可见的掉帧。载入、编辑、切乱序都会重建会话，在那几处调用
/// [`ArticleStats::compute`] 即可，render 只读缓存。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ArticleStats {
    /// 可打字符数 (与目标流等长，空格照算)。
    pub chars: usize,
    pub words: usize,
    pub paragraphs: usize,
    pub composition: Composition,
}

impl ArticleStats {
    pub fn compute(article: &Article) -> Self {
        Self {
            chars: article.char_count_without_newlines(),
            words: article.word_count(),
            paragraphs: article.paragraph_count(),
            composition: article.composition(),
        }
    }
}

/// 文章仓库：内存里保存全部文章，落盘为一篇一个 JSON 文件。
#[derive(Clone, Debug)]
pub struct ArticleRepo {
    dir: PathBuf,
    items: Vec<Article>,
    /// 最近一次被删除的文章，供「撤销删除」恢复。
    last_deleted: Option<Article>,
    /// 最近一次 [`ArticleRepo::reload`] 里读不出来或解析失败的文件与原因。
    corrupt: Vec<(PathBuf, String)>,
    /// 加载、迁移或首次安装内置文章时遇到的问题；启动后由界面一次性提示。
    issues: Vec<String>,
    /// 内容版本号：每次增删改都自增，文章列表据此判断要不要重建表格快照。
    revision: u64,
}

impl ArticleRepo {
    pub fn load(paths: &Paths) -> Self {
        let mut repo = Self {
            dir: paths.articles.clone(),
            items: Vec::new(),
            last_deleted: None,
            corrupt: Vec::new(),
            issues: Vec::new(),
            revision: 0,
        };
        repo.reload();
        // 旧版内置文章的标题迁移：已有文章库里那一篇也要跟着改名。
        repo.migrate_seed_title("通用规范汉字表", "一级字表");
        if repo.items.is_empty() && !paths.seed.join(".seeded").exists() {
            // 有一篇没写成功就不落「已安装」标记：下次启动 items 仍为空，会再试一次。
            // 全部成功才落标记，磁盘满或只读的首次启动不至于把内置文章永久跳过。
            if repo.install_seeds() == 0 {
                let marker = paths.seed.join(".seeded");
                if let Err(error) = fs::write(&marker, b"1") {
                    crate::applog::write(&format!(
                        "[错误] 写入首启标记 {} 失败：{error}",
                        marker.display()
                    ));
                }
            }
            repo.reload();
        }
        repo.sort_items();
        repo
    }

    pub fn items(&self) -> &[Article] {
        &self.items
    }

    /// 内容版本号：增删改一次就变一次，供界面判断缓存是否过期。
    pub fn revision(&self) -> u64 {
        self.revision
    }

    fn bump_revision(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn get(&self, id: &str) -> Option<&Article> {
        self.items.iter().find(|article| article.id == id)
    }

    /// 「不熟字词」面板要显示的全部词；没有那一篇时为空。
    ///
    /// 面板每帧都要读，调用方按 [`Self::revision`] 缓存这一份即可，
    /// 不必每帧对正文做一次 `split_whitespace`。
    pub fn unfamiliar_words(&self) -> Vec<String> {
        self.items
            .iter()
            .find(|article| article.title == UNFAMILIAR_TITLE || article.is_unfamiliar())
            .map(Article::unfamiliar_words)
            .unwrap_or_default()
    }

    pub fn title_exists(&self, title: &str, except_id: Option<&str>) -> bool {
        self.items
            .iter()
            .any(|article| article.title == title && Some(article.id.as_str()) != except_id)
    }

    pub fn reload(&mut self) {
        self.bump_revision();
        self.items.clear();
        self.corrupt.clear();
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) => {
                // 目录读不出来 (权限、路径被同名文件占住、磁盘异常等)：内存里没有任何
                // 文章，`title_exists` / `get` 都会失真。必须留下可见状态，不能静默当空库。
                let message = format!(
                    "读取文章目录失败 ({}), 文章列表可能不完整：{error}",
                    self.dir.display()
                );
                crate::applog::write(&format!("[错误] {message}"));
                if !self.issues.contains(&message) {
                    self.issues.push(message);
                }
                return;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let text = match fs::read_to_string(&path) {
                Ok(text) => text,
                Err(error) => {
                    self.corrupt.push((path, error.to_string()));
                    continue;
                }
            };
            match serde_json::from_str::<Article>(&text) {
                Ok(mut article) => {
                    let stem = file_stem(&path);
                    if article.id.is_empty() {
                        article.id = stem;
                    } else if !valid_article_id(&article.id) {
                        // 磁盘上的 id 直接决定 `<id>.json` 拼到哪儿：`..\..\x` 能让
                        // 保存 / 删除落到文章目录之外。降级成文件名 (它本身一定安全)
                        // 并记进 corrupt，界面启动后会提示。
                        let bad = std::mem::replace(&mut article.id, stem);
                        self.corrupt
                            .push((path, format!("id {bad:?} 含路径成分，已降级为文件 stem")));
                    }
                    self.items.push(article);
                }
                Err(error) => self.corrupt.push((path, error.to_string())),
            }
        }
    }

    /// 最近一次重载里读不出来或解析失败的文件与原因；不静默丢弃。
    pub fn corrupt(&self) -> &[(PathBuf, String)] {
        &self.corrupt
    }

    /// 加载阶段遇到的问题 (目录读不出来、内置文章写盘失败等)；启动后一次性提示。
    pub fn startup_issues(&self) -> &[String] {
        &self.issues
    }

    fn sort_items(&mut self) {
        self.items.sort_by(|a, b| {
            b.modified_at
                .cmp(&a.modified_at)
                .then_with(|| b.created_at.cmp(&a.created_at))
                .then_with(|| a.title.cmp(&b.title))
        });
    }

    /// 内置文章改名：只改 `Builtin` 的那一篇，目标标题已被占用时保持原样。
    ///
    /// 先写盘、成功后才改内存：写盘失败时两边保持一致，下次启动会再试一次。
    fn migrate_seed_title(&mut self, old_title: &str, new_title: &str) {
        let Some(article) = self
            .items
            .iter()
            .find(|article| article.source == ArticleSource::Builtin && article.title == old_title)
            .cloned()
        else {
            return;
        };
        let id = article.id.clone();
        if self.title_exists(new_title, Some(&id)) {
            return;
        }
        let mut renamed = article;
        renamed.title = new_title.to_string();
        renamed.modified_at = now_secs();
        let written = article_path(&self.dir, &renamed.id)
            .map_err(|error| error.to_string())
            .and_then(|path| {
                serde_json::to_string_pretty(&renamed)
                    .map_err(|error| error.to_string())
                    .and_then(|text| {
                        crate::fsutil::write_atomic(&path, &text).map_err(|error| error.to_string())
                    })
            });
        if let Err(error) = written {
            let message = format!("迁移内置文章标题「{old_title}」失败：{error}");
            crate::applog::write(&format!("[错误] {message}"));
            if !self.issues.contains(&message) {
                self.issues.push(message);
            }
            return;
        }
        if let Some(slot) = self.items.iter_mut().find(|slot| slot.id == id) {
            *slot = renamed;
        }
        self.bump_revision();
    }

    /// 新增或更新一篇文章，返回其 id。修改时间自动刷新。
    pub fn save(&mut self, mut article: Article) -> Result<String> {
        fs::create_dir_all(&self.dir)
            .with_context(|| format!("创建文章目录失败: {}", self.dir.display()))?;
        if article.id.is_empty() {
            article.id = make_id(&article.title, self.items.iter().map(|a| a.id.as_str()));
            article.created_at = now_secs();
        }
        article.modified_at = now_secs();
        let path = article_path(&self.dir, &article.id)?;
        let text = serde_json::to_string_pretty(&article)?;
        crate::fsutil::write_atomic(&path, &text)
            .with_context(|| format!("写入文章失败: {}", path.display()))?;
        let id = article.id.clone();
        match self.items.iter_mut().find(|slot| slot.id == id) {
            Some(slot) => *slot = article,
            None => self.items.push(article),
        }
        self.sort_items();
        self.bump_revision();
        Ok(id)
    }

    /// 按标题保存：标题已存在时覆盖那篇 (「保存」的覆盖确认之后走这里)。
    pub fn save_by_title(&mut self, title: &str, content: &str) -> Result<String> {
        let existing = self
            .items
            .iter()
            .find(|article| article.title == title)
            .cloned();
        let mut article = Article::new(title, content, ArticleSource::Imported);
        if let Some(old) = existing {
            article.id = old.id;
            article.created_at = old.created_at;
            article.best_cpm = old.best_cpm;
            article.source = old.source;
        }
        self.save(article)
    }

    pub fn rename(&mut self, id: &str, title: &str) -> Result<()> {
        let title = title.trim();
        if title.is_empty() {
            bail!("文章名称不能为空");
        }
        if self.title_exists(title, Some(id)) {
            bail!("已经有同名文章：{title}");
        }
        let mut article = self
            .get(id)
            .cloned()
            .with_context(|| format!("找不到文章 {id}"))?;
        article.title = title.to_string();
        self.save(article)?;
        Ok(())
    }

    /// 复制一篇文章，标题加「副本」后缀并保证不重名。
    pub fn duplicate(&mut self, id: &str) -> Result<String> {
        let article = self
            .get(id)
            .cloned()
            .with_context(|| format!("找不到文章 {id}"))?;
        let base = format!("{} 副本", article.title);
        let mut title = base.clone();
        let mut index = 2;
        while self.title_exists(&title, None) {
            title = format!("{base} {index}");
            index += 1;
        }
        let mut copy = Article::new(title, article.content.clone(), article.source);
        copy.best_cpm = None;
        self.save(copy)
    }

    pub fn delete(&mut self, id: &str) -> Result<()> {
        let path = article_path(&self.dir, id)?;
        if path.exists() {
            fs::remove_file(&path).with_context(|| format!("删除文章失败: {}", path.display()))?;
        }
        if let Some(index) = self.items.iter().position(|article| article.id == id) {
            self.last_deleted = Some(self.items.remove(index));
        }
        self.bump_revision();
        Ok(())
    }

    /// 现在有没有可撤销的删除：没有时「撤销删除」按钮显示禁用态。
    pub fn can_undo(&self) -> bool {
        self.last_deleted.is_some()
    }

    /// 撤销最近一次删除，返回被恢复的文章标题。
    pub fn undo_delete(&mut self) -> Result<Option<String>> {
        let Some(article) = self.last_deleted.take() else {
            return Ok(None);
        };
        let title = article.title.clone();
        self.save(article)?;
        Ok(Some(title))
    }

    /// 记录一次完整打完的最佳速度 (只在更大时更新)。
    ///
    /// 写盘失败时返回错误，内存里的文章也不动：磁盘上还是旧记录，界面就不该先涨上去。
    pub fn update_best(&mut self, id: &str, cpm: f32) -> Result<bool> {
        let Some(article) = self.get(id).cloned() else {
            return Ok(false);
        };
        if !cpm.is_finite() || cpm <= 0.0 {
            return Ok(false);
        }
        if article.best_cpm.is_some_and(|best| best >= cpm) {
            return Ok(false);
        }
        let mut article = article;
        article.best_cpm = Some(cpm);
        // 最佳记录不该把文章顶到列表最前面：保留原来的修改时间。
        let path = article_path(&self.dir, &article.id)?;
        let text = serde_json::to_string_pretty(&article)?;
        crate::fsutil::write_atomic(&path, &text)
            .with_context(|| format!("写入文章失败: {}", path.display()))?;
        if let Some(slot) = self.items.iter_mut().find(|slot| slot.id == id) {
            *slot = article;
        }
        self.bump_revision();
        Ok(true)
    }

    /// 把一份已经读入、规整好的文件落盘。重名时自动加序号，不覆盖已有文章。
    pub fn commit_import(&mut self, pending: PendingImport) -> Result<String> {
        let mut article = Article::new(pending.title, pending.content, ArticleSource::Imported);
        let base = article.title.clone();
        let mut index = 2;
        while self.title_exists(&article.title, None) {
            article.title = format!("{base} ({index})");
            index += 1;
        }
        self.save(article)
    }

    /// 首次启动时安装内置文章，返回写盘失败的篇数。
    ///
    /// 失败不能静默吞掉：列表会空着，用户只看到「没有文章」。每一篇都要写日志，
    /// 并汇总进 [`ArticleRepo::startup_issues`]，由启动后的状态栏一次性提示。
    pub fn install_seeds(&mut self) -> usize {
        let now = now_secs();
        let mut failed = 0usize;
        for (index, (title, content)) in SEED_ARTICLES.iter().enumerate() {
            let mut article = Article::new(*title, *content, ArticleSource::Builtin);
            article.created_at = now.saturating_sub(index as u64);
            if let Err(error) = self.save(article) {
                failed += 1;
                let message = format!("写入内置文章《{title}》失败：{error}");
                crate::applog::write(&format!("[错误] {message}"));
                self.issues.push(message);
            }
        }
        failed
    }

    /// 把缺的内置示例补回来，返回补了几篇。
    pub fn restore_seeds(&mut self) -> usize {
        let now = now_secs();
        let mut added = 0usize;
        for (title, content) in SEED_ARTICLES.iter() {
            let exists = self
                .items
                .iter()
                .any(|article| article.source == ArticleSource::Builtin && article.title == *title);
            if exists {
                continue;
            }
            let mut article = Article::new(*title, *content, ArticleSource::Builtin);
            article.created_at = now.saturating_sub(added as u64);
            if self.save(article).is_ok() {
                added += 1;
            }
        }
        added
    }

    /// 累积不熟字词：没有那篇特殊文章时自动重建，已有则去重追加。
    ///
    /// 返回是否真的写入了新词。
    pub fn add_unfamiliar(&mut self, words: &[String]) -> Result<bool> {
        let incoming: Vec<&String> = words
            .iter()
            .filter(|word| !word.trim().is_empty())
            .collect();
        if incoming.is_empty() {
            return Ok(false);
        }
        let existing = self
            .items
            .iter()
            .find(|article| article.title == UNFAMILIAR_TITLE || article.is_unfamiliar())
            .cloned();
        let mut article = match existing {
            Some(mut article) => {
                article.source = ArticleSource::Unfamiliar;
                article
            }
            None => Article::new(UNFAMILIAR_TITLE, "", ArticleSource::Unfamiliar),
        };
        let mut known: HashSet<String> = article.unfamiliar_words().into_iter().collect();
        let mut changed = false;
        for word in incoming {
            let word = word.trim().to_string();
            if known.insert(word.clone()) {
                if !article.content.is_empty() {
                    article.content.push(' ');
                }
                article.content.push_str(&word);
                changed = true;
            }
        }
        if changed {
            self.save(article)?;
        }
        Ok(changed)
    }
}

/// 导入文章的字数上限 (按非空白字符计)。
pub const IMPORT_CHAR_CAP: usize = 20_000;

/// 一篇已读入、规整好、但还没落盘的导入文章。
///
/// 先由 [`prepare_import`] 读出来，超过上限时让用户决定「截断继续」还是「取消」，
/// 确认后才交给 [`ArticleRepo::commit_import`]：取消时文件与文章库都不动。
#[derive(Clone, Debug)]
pub struct PendingImport {
    pub title: String,
    /// 已按 [`IMPORT_CHAR_CAP`] 裁剪过的正文。
    pub content: String,
    /// 原文的非空白字符数。
    pub total_chars: usize,
    /// 保留部分的非空白字符数。
    pub kept_chars: usize,
    pub truncated: bool,
}

impl PendingImport {
    /// 弹窗里的说明：原文多少字、会保留多少字。
    pub fn truncated_message(&self) -> String {
        format!(
            "《{}》原文 {} 字，超过上限 {} 字，继续导入只会保留前 {} 字。\n\
             点「取消」则跳过这一篇，文件与文章库都不会改动。",
            self.title, self.total_chars, IMPORT_CHAR_CAP, self.kept_chars
        )
    }
}

/// 读取并规整一篇待导入的文件；超过上限时只裁剪、不落盘。
pub fn prepare_import(path: &Path) -> Result<PendingImport> {
    let raw = fs::read(path).with_context(|| format!("读取文件失败: {}", path.display()))?;
    let text = decode_text(&raw);
    let is_markdown = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"));
    let text = if is_markdown {
        markdown_to_text(&text)
    } else {
        text
    };
    let content = normalise_content(&text);
    if content.trim().is_empty() {
        bail!("文件 {} 中没有可用文字", path.display());
    }
    let total_chars = non_whitespace_count(&content);
    let (content, truncated) = cap_content(&content, IMPORT_CHAR_CAP);
    let kept_chars = non_whitespace_count(&content);
    let title = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .unwrap_or_else(|| "未命名".into());
    Ok(PendingImport {
        title,
        content,
        total_chars,
        kept_chars,
        truncated,
    })
}

/// 非空白字符数：导入上限与提示里的「多少字」都按这个口径算。
pub fn non_whitespace_count(content: &str) -> usize {
    content.chars().filter(|ch| !ch.is_whitespace()).count()
}

/// 把正文裁到至多 `cap` 个非空白字符，返回裁剪结果与「是否裁过」。
pub fn cap_content(content: &str, cap: usize) -> (String, bool) {
    let mut kept = String::new();
    let mut counted = 0usize;
    for ch in content.chars() {
        if !ch.is_whitespace() {
            if counted == cap {
                return (kept, true);
            }
            counted += 1;
        }
        kept.push(ch);
    }
    (kept, false)
}

/// 规整正文：统一换行、去掉行尾空白与首尾空行。
pub fn normalise_content(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    // 先记下首尾第一个 / 最后一个非空行，再切片拼接：原先 `lines.remove(0)` 在
    // 大量首部空行时是 O(n²) (每删一行都搬整个 Vec)。
    let lines: Vec<&str> = text.split('\n').map(str::trim_end).collect();
    let start = lines
        .iter()
        .position(|line| !line.trim().is_empty())
        .unwrap_or(lines.len());
    let end = lines
        .iter()
        .rposition(|line| !line.trim().is_empty())
        .map_or(start, |last| last + 1);
    lines[start..end].join("\n")
}

/// 把 Markdown 转成纯文本：删掉格式字符，保留文字内容。
pub fn markdown_to_text(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut in_code_fence = false;
    for line in text.replace("\r\n", "\n").split('\n') {
        let trimmed = line.trim_start();
        // 代码围栏：去掉围栏那一行本身，围栏里的内容原样保留。
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_code_fence = !in_code_fence;
            continue;
        }
        if in_code_fence {
            out.push(line.to_string());
            continue;
        }
        let line = line.to_string();
        let without_indent = line.trim_start();
        let line = if without_indent.starts_with('#')
            || without_indent.starts_with('>')
            || without_indent.starts_with("- ")
            || without_indent.starts_with("* ")
            || without_indent.starts_with("+ ")
            || is_horizontal_rule(without_indent)
            || is_ordered_list_item(without_indent)
        {
            strip_block_marker(&line)
        } else {
            line
        };
        out.push(strip_inline_markdown(&line));
    }
    out.join("\n")
}

fn is_horizontal_rule(line: &str) -> bool {
    let compact: String = line.chars().filter(|ch| !ch.is_whitespace()).collect();
    compact.len() >= 3
        && (compact.chars().all(|ch| ch == '-')
            || compact.chars().all(|ch| ch == '*')
            || compact.chars().all(|ch| ch == '_'))
}

/// `2. 版本` / `2) 版本` 是有序列表项；`2.5 版本` 这种小数不是 —— 序号后面必须
/// 紧跟空白 (或整行只有序号)，否则正文里的小数点会被当成列表标记剥掉。
fn is_ordered_list_item(line: &str) -> bool {
    let Some(index) = line.find(['.', ')']) else {
        return false;
    };
    let head = &line[..index];
    if head.is_empty() || !head.chars().all(|ch| ch.is_ascii_digit()) {
        return false;
    }
    let rest = &line[index + 1..];
    rest.is_empty() || rest.chars().next().is_some_and(char::is_whitespace)
}

fn strip_block_marker(line: &str) -> String {
    let indent_len = line.len() - line.trim_start().len();
    let indent = &line[..indent_len];
    let trimmed = line.trim_start();
    if is_horizontal_rule(trimmed) {
        return String::new();
    }
    let mut rest = trimmed;
    // 引用 / 列表前缀可以嵌套 (`> - 1.`)，但有序序号只剥一层：`1. 2. 正文` 里
    // 第二个「2.」是正文，不该继续当标记吞掉。
    let mut stripped_ordered = false;
    loop {
        let before = rest;
        rest = rest.strip_prefix('>').map(str::trim_start).unwrap_or(rest);
        for marker in ["- ", "* ", "+ "] {
            if let Some(stripped) = rest.strip_prefix(marker) {
                rest = stripped;
                break;
            }
        }
        if !stripped_ordered
            && is_ordered_list_item(rest)
            && let Some((_head, tail)) = rest.split_once(['.', ')'])
        {
            rest = tail.trim_start();
            stripped_ordered = true;
        }
        if rest.starts_with('#') {
            rest = rest.trim_start_matches('#').trim_start();
        }
        if rest == before {
            break;
        }
    }
    format!("{indent}{rest}")
}

fn strip_inline_markdown(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '!' => {
                // 图片：![alt](url) 只留 alt；没有 alt 就整段丢掉。
                if chars.get(i + 1) == Some(&'[')
                    && let Some((alt, next)) = read_bracketed(&chars, i + 1)
                {
                    out.push_str(&alt);
                    i = skip_parens(&chars, next);
                    continue;
                }
                i += 1;
            }
            '[' => {
                if let Some((label, next)) = read_bracketed(&chars, i) {
                    out.push_str(&label);
                    i = skip_parens(&chars, next);
                    continue;
                }
                i += 1;
            }
            '`' => {
                // 行内代码：去掉一对反引号，内容保留。
                let ticks = chars[i..].iter().take_while(|ch| **ch == '`').count();
                if let Some(end) = find_backticks(&chars, i + ticks, ticks) {
                    out.extend(&chars[i + ticks..end]);
                    i = end + ticks;
                    continue;
                }
                i += ticks;
            }
            '*' | '_' | '~' => {
                // 强调标记直接去掉；连续多个 (如 **bold**) 一次处理掉。
                let mark = chars[i];
                let run = chars[i..].iter().take_while(|ch| **ch == mark).count();
                // 下划线在单词内部 (snake_case) 不是标记，保留。
                let inside_word = mark == '_'
                    && i > 0
                    && chars[i - 1].is_alphanumeric()
                    && chars.get(i + run).is_some_and(|ch| ch.is_alphanumeric());
                if !inside_word {
                    i += run;
                    continue;
                }
                out.push(chars[i]);
                i += 1;
            }
            '\\' => {
                if let Some(next) = chars.get(i + 1) {
                    out.push(*next);
                    i += 2;
                } else {
                    i += 1;
                }
            }
            '<' => {
                // 简单的 HTML 标签：整段丢掉；不是标签就保留。
                if let Some(end) = chars[i..].iter().position(|ch| *ch == '>') {
                    let tag: String = chars[i + 1..i + end].iter().collect();
                    if tag
                        .trim_start_matches('/')
                        .chars()
                        .next()
                        .is_some_and(|ch| ch.is_ascii_alphabetic())
                    {
                        i += end + 1;
                        continue;
                    }
                }
                out.push('<');
                i += 1;
            }
            '|' => {
                // 表格的分隔竖线换成空格。
                out.push(' ');
                i += 1;
            }
            ch => {
                out.push(ch);
                i += 1;
            }
        }
    }
    // 表格的分隔行 `:---: | ---` 清成空行。
    let compact: String = out.chars().filter(|ch| !ch.is_whitespace()).collect();
    if !compact.is_empty()
        && compact
            .chars()
            .all(|ch| ch == '-' || ch == ':' || ch == '|' || ch == '=')
    {
        return String::new();
    }
    out
}

fn read_bracketed(chars: &[char], open: usize) -> Option<(String, usize)> {
    if chars.get(open) != Some(&'[') {
        return None;
    }
    let mut depth = 0usize;
    for (offset, ch) in chars[open..].iter().enumerate() {
        match ch {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    let inner: String = chars[open + 1..open + offset].iter().collect();
                    return Some((inner, open + offset + 1));
                }
            }
            _ => {}
        }
    }
    None
}

/// `next` 指向 `(url)` 的左括号时跳过整段，返回右括号之后的位置。
fn skip_parens(chars: &[char], next: usize) -> usize {
    if chars.get(next) != Some(&'(') {
        return next;
    }
    let mut depth = 0usize;
    for (offset, ch) in chars[next..].iter().enumerate() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return next + offset + 1;
                }
            }
            _ => {}
        }
    }
    chars.len()
}

fn find_backticks(chars: &[char], from: usize, count: usize) -> Option<usize> {
    let mut i = from;
    while i + count <= chars.len() {
        if chars[i..i + count].iter().all(|ch| *ch == '`') {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn is_practice_word(token: &str) -> bool {
    !token.is_empty()
        && token.chars().all(|ch| {
            crate::rime::analysis::is_han_kana_hangul(ch)
                || ch.is_ascii_alphanumeric()
                || ch == '\''
                || ch == '-'
        })
}

/// 分词乱序把哪些字符当分隔符：空白与中英文标点，分隔符本身不进入乱序结果。
///
/// 这张表是**唯一口径**：表里的字符按设计丢弃，表外的字符 (包括 `——`、`……`、
/// `《》` 这类标点) 必须原样保留。`scramble` 的字符守恒测试也用它。
fn is_separator(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '，' | '。'
                | '、'
                | '；'
                | '：'
                | '？'
                | '！'
                | '“'
                | '”'
                | '（'
                | '）'
                | ','
                | '.'
                | ';'
                | ':'
                | '?'
                | '!'
                | '"'
                | '('
                | ')'
        )
}

fn split_on_punctuation(content: &str) -> Vec<String> {
    content
        .split(is_separator)
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(str::to_string)
        .collect()
}

/// 文章 id 是否可安全地当成文件名：单个文件名，不含分隔符，且通过共用的
/// [`crate::fsutil::safe_name_component`] 校验 (`..`、`:`、控制字符、绝对路径)。
fn valid_article_id(id: &str) -> bool {
    !id.is_empty() && !id.contains(['\\', '/']) && crate::fsutil::safe_name_component(id).is_ok()
}

/// 文章 id 拼成 `<dir>/<id>.json`。
///
/// `reload` 时会把磁盘 JSON 里的 id 消毒，但 `save` / `delete` / `update_best`
/// 仍要各自校验一次：它们是公开入口，不能假设调用方一定来自 `reload`。
fn article_path(dir: &Path, id: &str) -> Result<PathBuf> {
    if !valid_article_id(id) {
        bail!("文章 id {id:?} 不是合法的文件名");
    }
    crate::fsutil::checked_join(dir, &format!("{id}.json"))
        .with_context(|| format!("文章 id {id:?} 不合法"))
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().to_string())
        .unwrap_or_default()
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn format_time(secs: u64) -> String {
    if secs == 0 {
        return "-".into();
    }
    use chrono::{Local, TimeZone as _};
    match Local.timestamp_opt(secs as i64, 0) {
        chrono::LocalResult::Single(time) => time.format("%Y-%m-%d %H:%M").to_string(),
        _ => "-".into(),
    }
}

fn make_id<'a>(title: &str, existing: impl Iterator<Item = &'a str>) -> String {
    let mut slug: String = title
        .chars()
        .filter(|ch| !matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        .filter(|ch| !ch.is_control())
        .collect();
    slug = slug.trim().to_string();
    if slug.is_empty() {
        slug = "article".into();
    }
    if slug.chars().count() > 24 {
        slug = slug.chars().take(24).collect();
    }
    let taken: Vec<&str> = existing.collect();
    let base = format!("{slug}-{}", now_secs());
    if !taken.contains(&base.as_str()) {
        return base;
    }
    for index in 1..1000 {
        let candidate = format!("{base}-{index}");
        if !taken.contains(&candidate.as_str()) {
            return candidate;
        }
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 有序列表标记只在序号后紧跟空白时成立，`2.5` 这类小数不是列表。
    #[test]
    fn ordered_list_markers_need_whitespace_after_the_number() {
        assert!(is_ordered_list_item("2. 版本"));
        assert!(is_ordered_list_item("2) 版本"));
        assert!(is_ordered_list_item("12."));
        assert!(!is_ordered_list_item("2.5 版本"), "小数不是列表");
        assert!(!is_ordered_list_item("2.5"));
        assert!(!is_ordered_list_item("版本 2.0"), "序号前不能有别的字");
    }

    /// Markdown 只剥一层有序序号：`1. 2. 正文` 里的 `2.` 属于正文。
    #[test]
    fn markdown_strips_only_one_ordered_list_marker() {
        assert_eq!(markdown_to_text("2.5 版本"), "2.5 版本");
        assert_eq!(markdown_to_text("1. 2. 正文"), "2. 正文");
        assert_eq!(markdown_to_text("> 1. 引用里的列表"), "引用里的列表");
    }

    /// Markdown 转纯文本：围栏里的内容保留、HTML 标签去掉、表格分隔行清空、
    /// 反斜杠转义保留被转义的字符、链接与图片只留文字。
    #[test]
    fn markdown_to_text_handles_fences_html_tables_and_escapes() {
        let markdown = r#"# 标题

```rust
fn main() {}
```

<div>网页文字</div>

| 甲 | 乙 |
| --- | --- |
| 1 | 2 |

转义 \*不是强调\*，行内 `code`，链接 [文字](https://example.com)，图片 ![图](a.png)。"#;
        let text = markdown_to_text(markdown);
        assert!(!text.contains("```"), "围栏标记要删掉：{text}");
        assert!(text.contains("fn main() {}"), "围栏里的内容保留：{text}");
        assert!(
            text.contains("网页文字") && !text.contains("<div>"),
            "HTML 标签去掉、文字保留：{text}"
        );
        assert!(!text.contains('|'), "表格竖线清掉：{text}");
        assert!(text.contains("甲") && text.contains("乙"), "{text}");
        assert!(
            text.lines()
                .any(|line| line.contains('1') && line.contains('2')),
            "表格单元格保留：{text}"
        );
        assert!(text.contains("转义 *不是强调*"), "转义后星号保留：{text}");
        assert!(text.contains("行内 code"), "行内代码去掉反引号：{text}");
        assert!(
            text.contains("链接 文字") && text.contains("图片 图"),
            "链接 / 图片只留文字：{text}"
        );
    }

    #[test]
    fn markdown_block_and_inline_markers() {
        assert_eq!(markdown_to_text("# 标题"), "标题");
        assert_eq!(markdown_to_text("> 引用"), "引用");
        assert_eq!(markdown_to_text("- 列表"), "列表");
        assert_eq!(markdown_to_text("**粗体** 与 `code`"), "粗体 与 code");
        assert_eq!(
            markdown_to_text("snake_case"),
            "snake_case",
            "词内下划线保留"
        );
        assert_eq!(strip_block_marker("  ## 二级"), "  二级", "缩进保留");
        assert_eq!(strip_block_marker("---"), "", "分隔线清成空行");
    }

    /// 导入上限按非空白字符算：裁到上限就停，返回是否裁过。
    #[test]
    fn cap_content_stops_at_the_non_whitespace_cap() {
        let (kept, truncated) = cap_content("ab cd", 2);
        assert!(truncated);
        assert_eq!(non_whitespace_count(&kept), 2);
        assert!(kept.starts_with("ab"), "{kept:?}");

        let (kept, truncated) = cap_content("ab cd", 4);
        assert!(!truncated);
        assert_eq!(kept, "ab cd");

        let (kept, truncated) = cap_content("  ", 0);
        assert!(!truncated, "没有非空白字符时不算裁过");
        assert_eq!(kept, "  ");
    }

    /// 文章 id 只留安全字符、截到 24 字；空标题退回 `article`。
    #[test]
    fn make_id_filters_and_truncates() {
        let id = make_id("  a/b:c*?\"<>|d  ", std::iter::empty());
        assert!(id.starts_with("abcd-"), "{id}");

        let long = make_id(&"甲".repeat(40), std::iter::empty());
        let (slug, stamp) = long.rsplit_once('-').expect("id 末尾有时间戳");
        assert_eq!(slug.chars().count(), 24, "{long}");
        assert!(!stamp.is_empty());

        assert!(make_id("   ", std::iter::empty()).starts_with("article-"));
    }

    /// 第 1、12、13 条的联合样本：破折号 / 书名号 / 制表符 / 组合字符走一遍
    /// 「导入规整 → 分词乱序 → 建会话」，字数、字符守恒与目标流都对得上。
    #[test]
    fn pipeline_sample_conserves_chars_and_aligns_counts() {
        let raw = "《春》——盼望着\t东风 e\u{0301}来了\n\n「引号」·间隔–破折—长";
        let article = Article::new("样本", raw, ArticleSource::Imported);
        let stream = crate::typing::engine::target_stream(&article.lines());
        assert_eq!(
            article.char_count_without_newlines(),
            stream.target.len(),
            "字符数与目标流一致 (制表符不计、组合字符归一)"
        );

        let mut rng = crate::article::scramble::Rng::new(7);
        let shuffled =
            crate::article::scramble::scramble(&article.content, OrderMode::Words, &mut rng);
        let mut got: Vec<char> = shuffled.chars().filter(|ch| !ch.is_whitespace()).collect();
        let mut want: Vec<char> = article
            .content
            .chars()
            .filter(|ch| !ch.is_whitespace() && !is_separator(*ch))
            .collect();
        got.sort_unstable();
        want.sort_unstable();
        assert_eq!(got, want, "只允许换序与空格分隔：{shuffled}");

        let shuffled_lines: Vec<String> = shuffled.lines().map(str::to_string).collect();
        let mut session = crate::typing::Session::from_lines(&shuffled_lines);
        let target_non_ws = stream
            .target
            .iter()
            .filter(|ch| !ch.is_whitespace())
            .count();
        let shuffled_non_ws = session
            .target
            .iter()
            .filter(|ch| !ch.is_whitespace())
            .count();
        assert_eq!(shuffled_non_ws, target_non_ws, "乱序不改变可打字数");

        // 按目标流原样打一遍：进度走完，不会卡在隐形字符或组合序列上。
        let typed: String = session.target.iter().collect();
        session.sync_from_text(&typed);
        assert!(session.is_finished());
    }

    /// 规整正文：首尾空行去掉、行尾空白去掉、中间空行保留；全空正文得到空串。
    #[test]
    fn normalise_content_trims_edges_and_line_ends() {
        let text = "\r\n  \r\n第一行  \r\n\n第二行\t\r\n  \r\n";
        assert_eq!(normalise_content(text), "第一行\n\n第二行");
        assert_eq!(normalise_content("\r\n  \r\n"), "");
    }

    #[test]
    fn char_count_includes_spaces_and_newlines() {
        let article = Article::new("t", "ab c\n\n丁", ArticleSource::Imported);
        assert_eq!(article.content, "ab c\n\n丁");
        assert_eq!(article.char_count(), 7);
        assert_eq!(
            article.char_count_without_newlines(),
            5,
            "只去掉换行，空格照算"
        );
    }

    /// 字数口径必须与目标流一致：制表符、隐形字符与组合形式都按「真正要打的字」算。
    #[test]
    fn char_count_without_newlines_matches_the_target_stream() {
        let article = Article::new(
            "t",
            "甲\t乙\u{200B}丙\n丁 e\u{0301}",
            ArticleSource::Imported,
        );
        let stream = crate::typing::engine::target_stream(&article.lines());
        assert_eq!(article.char_count_without_newlines(), stream.target.len());
        assert_eq!(
            article.char_count_without_newlines(),
            6,
            "甲 乙 丙 丁 空格 é；制表符与 ZWSP 不算，组合序列归一成一个字"
        );
        assert!(
            article.char_count() > article.char_count_without_newlines(),
            "带换行的总字符数仍然更多"
        );
    }

    #[test]
    fn word_count_counts_han_chars_and_latin_words() {
        let article = Article::new("t", "你好 world it's 2026 年", ArticleSource::Imported);
        assert_eq!(article.word_count(), 6);
    }

    /// 打字页的快照与逐项调用的结果一致 (缓存只是把同一份计算提前)。
    #[test]
    fn article_stats_snapshot_matches_the_individual_counters() {
        let article = Article::new("t", "春天\n来了 world\n\n第三段", ArticleSource::Imported);
        let stats = ArticleStats::compute(&article);
        assert_eq!(stats.chars, article.char_count_without_newlines());
        assert_eq!(stats.words, article.word_count());
        assert_eq!(stats.paragraphs, article.paragraph_count());
        assert_eq!(stats.composition, article.composition());
    }

    #[test]
    fn paragraph_count_ignores_blank_lines() {
        let article = Article::new("t", "第一段\n\n第二段\n第三段", ArticleSource::Imported);
        assert_eq!(article.paragraph_count(), 3);
    }

    /// 最佳记录没有时展示成空串：列表里应当留白，不写占位符。
    #[test]
    fn best_display_is_blank_without_a_record() {
        let mut article = Article::new("t", "内容", ArticleSource::Imported);
        assert_eq!(article.best_display(), "");
        article.best_cpm = Some(88.0);
        assert_eq!(article.best_display(), "88.0 字/分");
    }

    fn temp_repo(name: &str) -> ArticleRepo {
        let root =
            std::env::temp_dir().join(format!("intelligent-typer-2-{name}-{}", std::process::id()));
        let articles = root.join("articles");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&articles).unwrap();
        ArticleRepo {
            dir: articles,
            items: Vec::new(),
            last_deleted: None,
            corrupt: Vec::new(),
            issues: Vec::new(),
            revision: 0,
        }
    }

    fn temp_text_file(dir_name: &str, file_name: &str, content: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "intelligent-typer-2-{dir_name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(file_name);
        fs::write(&path, content).unwrap();
        path
    }

    /// 导入上限按非空白字符算：超长时能拿到原文与保留字数，落盘的只有前 20000 字。
    #[test]
    fn overlong_import_reports_the_cap_and_only_saves_the_head() {
        let path = temp_text_file(
            "import-cap",
            "长文.txt",
            &format!("{}\n{}", "甲".repeat(IMPORT_CHAR_CAP), "乙".repeat(5)),
        );
        let pending = prepare_import(&path).unwrap();
        assert!(pending.truncated);
        assert_eq!(pending.total_chars, IMPORT_CHAR_CAP + 5);
        assert_eq!(pending.kept_chars, IMPORT_CHAR_CAP);
        assert!(
            pending.truncated_message().contains("原文 20005 字"),
            "提示要写清原文字数：{}",
            pending.truncated_message()
        );
        assert!(pending.truncated_message().contains("前 20000 字"));

        let mut repo = temp_repo("import-cap-repo");
        let id = repo.commit_import(pending).unwrap();
        let article = repo.get(&id).unwrap();
        assert_eq!(article.char_count_without_newlines(), IMPORT_CHAR_CAP);
    }

    /// 没到上限的文件不触发截断，正文原样保留。
    #[test]
    fn short_import_is_not_truncated() {
        let path = temp_text_file("import-short", "短文.txt", "天地玄黄\n宇宙洪荒");
        let pending = prepare_import(&path).unwrap();
        assert!(!pending.truncated);
        assert_eq!(pending.total_chars, 8);
        assert_eq!(pending.content, "天地玄黄\n宇宙洪荒");
        assert!(pending.truncated_message().contains("原文 8 字"));
    }

    #[test]
    fn migrates_the_builtin_seed_title() {
        let mut repo = temp_repo("seed-rename");
        let id = repo
            .save(Article::new(
                "通用规范汉字表",
                "天地玄黄",
                ArticleSource::Builtin,
            ))
            .unwrap();

        repo.migrate_seed_title("通用规范汉字表", "一级字表");
        assert_eq!(repo.get(&id).unwrap().title, "一级字表");

        // 磁盘上的标题也要改掉；再跑一次是幂等的。
        let path = repo.dir.join(format!("{id}.json"));
        let saved: Article = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(saved.title, "一级字表");
        repo.migrate_seed_title("通用规范汉字表", "一级字表");
        assert_eq!(repo.items().len(), 1);
    }

    /// 迁移写盘失败时内存不能先改名：否则重启后内存与磁盘分叉、每次启动都重试。
    #[test]
    fn failed_seed_title_migration_keeps_memory_in_sync() {
        let mut repo = temp_repo("seed-rename-fail");
        let id = repo
            .save(Article::new(
                "通用规范汉字表",
                "天地玄黄",
                ArticleSource::Builtin,
            ))
            .unwrap();
        let path = repo.dir.join(format!("{id}.json"));
        let original = fs::metadata(&path).unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&path, readonly).unwrap();

        repo.migrate_seed_title("通用规范汉字表", "一级字表");
        assert_eq!(
            repo.get(&id).unwrap().title,
            "通用规范汉字表",
            "写盘失败时内存里的标题也必须保持原样"
        );
        assert_eq!(repo.startup_issues().len(), 1);
        assert!(
            repo.startup_issues()[0].contains("迁移内置文章标题"),
            "{:?}",
            repo.startup_issues()
        );
        let saved: Article = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved.title, "通用规范汉字表", "磁盘上同样不能改名");

        // 恢复可写后重试，内存与磁盘一起改成新标题。
        fs::set_permissions(&path, original).unwrap();
        repo.migrate_seed_title("通用规范汉字表", "一级字表");
        assert_eq!(repo.get(&id).unwrap().title, "一级字表");
        let saved: Article = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved.title, "一级字表");
    }

    /// 损坏的文章文件不再静默消失：重载时记下来，界面才能提示。
    #[test]
    fn reload_collects_corrupt_files_instead_of_dropping_them() {
        let mut repo = temp_repo("corrupt");
        let id = repo
            .save(Article::new("好的", "内容", ArticleSource::Imported))
            .unwrap();
        fs::write(repo.dir.join("broken.json"), "{ 不是 JSON").unwrap();
        repo.reload();
        assert_eq!(repo.items().len(), 1);
        assert_eq!(repo.get(&id).unwrap().title, "好的");
        let corrupt = repo.corrupt();
        assert_eq!(corrupt.len(), 1);
        assert_eq!(corrupt[0].0.file_name().unwrap(), "broken.json");
        assert!(!corrupt[0].1.is_empty(), "要带上解析失败的原因");

        // 下一次重载只看当前目录：删掉坏文件后提示就消失。
        fs::remove_file(repo.dir.join("broken.json")).unwrap();
        repo.reload();
        assert!(repo.corrupt().is_empty());
    }

    /// 磁盘 JSON 里的 id 带路径成分时：载入降级为文件 stem，并记进 corrupt。
    #[test]
    fn reload_sanitises_ids_with_path_components() {
        let mut repo = temp_repo("unsafe-id");
        let cases = [
            ("backslash.json", "..\\..\\evil"),
            ("slash.json", "a/b"),
            ("colon.json", "a:b"),
        ];
        for (file, bad_id) in cases {
            let mut article = Article::new(file, "内容", ArticleSource::Imported);
            article.id = bad_id.into();
            fs::write(
                repo.dir.join(file),
                serde_json::to_string(&article).unwrap(),
            )
            .unwrap();
        }

        repo.reload();
        let ids: Vec<&str> = repo.items().iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids.len(), 3);
        for (file, _) in cases {
            let stem = file.trim_end_matches(".json");
            assert!(ids.contains(&stem), "{file} 的 id 应降级为 {stem}：{ids:?}");
        }
        assert_eq!(repo.corrupt().len(), 3, "{:?}", repo.corrupt());
        assert!(
            repo.corrupt()
                .iter()
                .all(|(_, reason)| reason.contains("已降级")),
            "{:?}",
            repo.corrupt()
        );
    }

    /// 保存 / 删除这些公开入口也要挡住非法 id，不能只靠 reload 消毒。
    #[test]
    fn public_entry_points_reject_unsafe_ids() {
        let mut repo = temp_repo("unsafe-write");
        let outside = repo.dir.parent().unwrap().join("victim.json");
        fs::write(&outside, "保留").unwrap();

        let mut bad = Article::new("越界", "内容", ArticleSource::Imported);
        bad.id = "..\\victim".into();
        assert!(repo.save(bad).is_err(), "保存不能落到目录外");
        assert!(repo.delete("..\\victim").is_err(), "删除不能落到目录外");
        assert!(!repo.update_best("..\\victim", 120.0).unwrap());

        assert_eq!(fs::read_to_string(&outside).unwrap(), "保留");
        assert!(repo.items().is_empty());
    }

    /// 面板用的「不熟字词」快照：按追加顺序给出全部词，新增后能看到。
    #[test]
    fn repo_unfamiliar_words_snapshot_follows_additions() {
        let mut repo = temp_repo("unfamiliar-snapshot");
        assert!(repo.unfamiliar_words().is_empty());
        repo.add_unfamiliar(&["工".into(), "期".into()]).unwrap();
        assert_eq!(repo.unfamiliar_words(), vec!["工", "期"]);
        repo.add_unfamiliar(&["式".into(), "工".into()]).unwrap();
        assert_eq!(
            repo.unfamiliar_words(),
            vec!["工", "期", "式"],
            "去重且保序"
        );
    }

    /// 文章目录读不出来时不能静默当空库：要留下启动提示，且重复重载不重复堆积。
    #[test]
    fn reload_reports_an_unreadable_article_directory() {
        let mut repo = temp_repo("unreadable");
        fs::remove_dir(&repo.dir).unwrap();
        fs::write(&repo.dir, b"not a directory").unwrap();

        repo.reload();
        assert!(repo.items().is_empty());
        let issues = repo.startup_issues();
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert!(issues[0].contains("读取文章目录失败"), "{issues:?}");

        // 启动时 reload 可能被调用多次 (装完内置文章还会再来一次)。
        repo.reload();
        assert_eq!(repo.startup_issues().len(), 1, "同一条错误不要重复堆积");
    }

    /// 内置文章安装成功返回 0，失败则逐篇记日志与启动提示，不能静默当空库。
    #[test]
    fn install_seeds_reports_write_failures() {
        let mut repo = temp_repo("seeds-ok");
        assert_eq!(repo.install_seeds(), 0);
        assert_eq!(repo.items().len(), SEED_ARTICLES.len());
        assert!(repo.startup_issues().is_empty());

        // 把文章目录换成同名文件，让每一篇的写盘都失败。
        let mut broken = temp_repo("seeds-fail");
        fs::remove_dir_all(&broken.dir).unwrap();
        fs::write(&broken.dir, b"not a directory").unwrap();
        assert_eq!(broken.install_seeds(), SEED_ARTICLES.len());
        assert_eq!(broken.startup_issues().len(), SEED_ARTICLES.len());
        assert!(
            broken
                .startup_issues()
                .iter()
                .all(|issue| issue.contains("写入内置文章")),
            "{:?}",
            broken.startup_issues()
        );
    }

    /// 「撤销删除」按钮的可用态：删除前没有，删除后有，撤销后又没有。
    #[test]
    fn can_undo_follows_the_last_deleted_article() {
        let mut repo = temp_repo("can-undo");
        assert!(!repo.can_undo());
        let id = repo
            .save(Article::new("甲", "内容", ArticleSource::Imported))
            .unwrap();
        repo.delete(&id).unwrap();
        assert!(repo.can_undo());
        assert_eq!(repo.undo_delete().unwrap().as_deref(), Some("甲"));
        assert!(!repo.can_undo());
    }

    #[test]
    fn revision_advances_on_every_change() {
        let mut repo = temp_repo("revision");
        let start = repo.revision();
        let id = repo
            .save(Article::new("甲", "内容", ArticleSource::Imported))
            .unwrap();
        let saved = repo.revision();
        assert!(saved > start, "保存后版本号要变");

        assert!(repo.update_best(&id, 90.0).unwrap());
        let best = repo.revision();
        assert!(best > saved, "最佳记录变化后版本号要变");

        // 更低的记录不写入，也不该打扰界面。
        assert!(!repo.update_best(&id, 10.0).unwrap());
        assert_eq!(repo.revision(), best);

        repo.delete(&id).unwrap();
        let deleted = repo.revision();
        assert!(deleted > best, "删除后版本号要变");
        assert!(!repo.update_best(&id, 100.0).unwrap());
        assert_eq!(repo.revision(), deleted);
    }

    /// 标题查重不带例外时，正在编辑的那一篇也算「已存在」——保存按钮据此弹覆盖确认。
    #[test]
    fn title_exists_without_an_exception_sees_the_loaded_article() {
        let mut repo = temp_repo("title-exists");
        let id = repo
            .save(Article::new("甲", "内容", ArticleSource::Imported))
            .unwrap();
        assert!(repo.title_exists("甲", None));
        assert!(!repo.title_exists("甲", Some(id.as_str())));
    }

    #[test]
    fn save_by_title_overwrites_and_keeps_history() {
        let mut repo = temp_repo("overwrite");
        let id = repo
            .save(Article::new("甲", "旧内容", ArticleSource::Imported))
            .unwrap();
        let old = repo.get(&id).unwrap().clone();
        let mut with_best = old.clone();
        with_best.best_cpm = Some(88.0);
        repo.save(with_best).unwrap();

        let same = repo.save_by_title("甲", "新内容").unwrap();
        assert_eq!(same, id, "同名保存要覆盖原来那篇");
        let saved = repo.get(&id).unwrap();
        assert_eq!(saved.content, "新内容");
        assert_eq!(saved.created_at, old.created_at, "创建时间不变");
        assert_eq!(saved.best_cpm, Some(88.0), "最佳记录不因编辑而丢");
    }

    #[test]
    fn best_record_only_moves_up_and_keeps_the_modified_time() {
        let mut repo = temp_repo("best");
        let id = repo
            .save(Article::new("甲", "内容", ArticleSource::Imported))
            .unwrap();
        let modified = repo.get(&id).unwrap().modified_at;
        assert!(repo.update_best(&id, 80.0).unwrap());
        assert_eq!(repo.get(&id).unwrap().best_cpm, Some(80.0));
        assert_eq!(
            repo.get(&id).unwrap().modified_at,
            modified,
            "记录不刷新修改时间"
        );
        assert!(!repo.update_best(&id, 70.0).unwrap(), "更慢的一次不覆盖");
        assert_eq!(repo.get(&id).unwrap().best_cpm, Some(80.0));
        assert!(repo.update_best(&id, 95.0).unwrap());
        assert_eq!(repo.get(&id).unwrap().best_cpm, Some(95.0));
        assert!(!repo.update_best(&id, f32::NAN).unwrap(), "非有限值忽略");
    }

    #[test]
    fn duplicate_and_undo_delete_keep_titles_unique() {
        let mut repo = temp_repo("duplicate");
        let id = repo
            .save(Article::new("甲", "内容", ArticleSource::Imported))
            .unwrap();
        let first = repo.duplicate(&id).unwrap();
        let second = repo.duplicate(&id).unwrap();
        assert_eq!(repo.get(&first).unwrap().title, "甲 副本");
        assert_eq!(repo.get(&second).unwrap().title, "甲 副本 2");

        repo.delete(&id).unwrap();
        assert!(repo.get(&id).is_none());
        assert_eq!(repo.undo_delete().unwrap().as_deref(), Some("甲"));
        assert!(repo.get(&id).is_some());
    }

    #[test]
    fn unfamiliar_article_is_recreated_after_delete() {
        let mut repo = temp_repo("unfamiliar");

        assert!(repo.add_unfamiliar(&["工".into(), "期".into()]).unwrap());
        let id = repo
            .items()
            .iter()
            .find(|article| article.title == UNFAMILIAR_TITLE)
            .map(|article| article.id.clone())
            .expect("不熟字词文章已建立");
        assert_eq!(
            repo.get(&id).unwrap().unfamiliar_words(),
            vec!["工".to_string(), "期".to_string()]
        );

        repo.delete(&id).unwrap();
        assert!(!repo.items().iter().any(|a| a.title == UNFAMILIAR_TITLE));

        // 删掉之后只要再出现不熟字词，就自动重建。
        assert!(repo.add_unfamiliar(&["工期".into()]).unwrap());
        let rebuilt = repo
            .items()
            .iter()
            .find(|article| article.title == UNFAMILIAR_TITLE)
            .expect("自动重建");
        assert_eq!(rebuilt.unfamiliar_words(), vec!["工期".to_string()]);
        let _ = fs::remove_dir_all(&repo.dir);
    }

    #[test]
    fn markdown_formatting_is_removed() {
        let source = "# 标题\n\n这是 **粗体** 与 [链接](https://example.com)，还有 `代码`。\n\n- 列表项\n> 引用\n\n![图](a.png)\n";
        let text = markdown_to_text(source);
        assert_eq!(
            text.trim(),
            "标题\n\n这是 粗体 与 链接，还有 代码。\n\n列表项\n引用\n\n图"
        );
    }
}
