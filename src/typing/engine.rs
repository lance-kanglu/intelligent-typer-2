//! 跟打状态机。
//!
//! 引擎不理解 UI，只接受一个动作：[`Session::sync_from_text`]，把输入框里的整段
//! 文字换算成逐字状态 (`states`)、位置 (`pos`) 与统计 (`stats`)。界面只负责把
//! 文字喂进来，再把 `states` 画出来。
//!
//! 录入用的是系统输入法，引擎不比对编码，码表只用来给「当前字/词怎么打」的提示。
//!
//! 计时可以暂停：输入框失焦或窗口退到后台时调用 [`Session::set_paused`]，
//! 暂停的那段时长不计入用时。**计时的开关只归它管** —— 文本同步与按键都不得把
//! 暂停中的表重新拉起来。

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use unicode_normalization::UnicodeNormalization;

use crate::rime::RimeDict;

use super::KeyKind;
use super::stats::{Metrics, TypingStats};

/// 编码提示的粒度。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HintMode {
    /// 最短匹配：只提示当前这个字 (词) 的编码。
    #[default]
    Shortest,
    /// 最长匹配：按码表对文章做最大匹配分词，优先提示当前位置最长的词。
    Longest,
}

impl HintMode {
    /// 设置页下拉菜单里的两项，从上到下。
    pub fn all() -> [HintMode; 2] {
        [HintMode::Shortest, HintMode::Longest]
    }

    pub fn label(self) -> &'static str {
        match self {
            HintMode::Shortest => "最短匹配",
            HintMode::Longest => "最长匹配",
        }
    }
}

/// 当前位置的练习单元与它的编码提示。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hint {
    /// 要打的单元：最短模式是一个字，最长模式下尽量取到词 (取决于码表)。
    pub text: String,
    /// 该单元的全部编码，简码在前。
    pub codes: Vec<String>,
    /// 重码：与它共用这些编码的其他字、词。
    pub others: Vec<String>,
}

impl Hint {
    /// 该单元占几个字符，供文章区圈出高亮范围。
    pub fn char_len(&self) -> usize {
        self.text.chars().count().max(1)
    }
}

/// 单个字符的练习状态。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CharState {
    /// 还没打到。
    Pending,
    /// 已正确上屏。
    Correct,
    /// 打错过。
    Wrong,
}

/// 文章行拆出来的目标字符流与展示文本。
///
/// 目标下标空间的**唯一**出口：`Session::from_lines` 与文章区逐字着色都从这里取。
/// 两处各推一遍的话，只要过滤规则差一个字符，高亮就会整体错位。
pub struct TargetStream {
    /// 待打字符：已剔除控制字符与隐形格式字符，并做过 NFC 归一。
    pub target: Vec<char>,
    /// 展示文本：行间以 `\n` 相连、行内与 `target` 同源 (同一套清洗)。
    pub text: String,
    /// 每个目标字符在 `text` 里的字节偏移，与 `target` 等长。
    pub byte_of: Vec<usize>,
}

/// 目标字符流里保留的字符：滤掉控制字符与不可见的格式字符 (与 `sync_from_text`
/// 的录入侧同一口径)。
///
/// **这是分流规则的唯一一份**：[`target_stream`] 逐字符用它，文章的字数
/// ([`crate::article::Article::char_count`]) 也用它 —— 两边各写一遍的话，
/// 文章卡片里那个「N 字」与打字页信息栏就会对不上。
pub fn is_target_char(ch: char) -> bool {
    !ch.is_control() && !is_invisible(ch)
}

/// 肉眼看不见、也打不出来的格式字符 (Unicode `Cf` 与几个历史遗留空白)。
///
/// ZWSP、软连字符、中段 BOM、方向标记这类字符如果进了目标流，进度会永远卡在
/// 那个位置：用户看不见它，输入法也不会替它上屏。`char::is_control` 只覆盖
/// `Cc`，管不到 `Cf`，所以这里单独列一张表。
fn is_invisible(ch: char) -> bool {
    matches!(ch as u32,
        0x00AD              // 软连字符
        | 0x061C            // 阿拉伯字母标记
        | 0x180E            // 蒙古文元音分隔符
        | 0x200B..=0x200F   // ZWSP / ZWNJ / ZWJ / LRM / RLM
        | 0x202A..=0x202E   // 方向嵌入与覆盖
        | 0x2060..=0x2064   // word joiner 等
        | 0x2066..=0x206F   // 方向隔离与废弃格式字符
        | 0xFEFF            // BOM / 零宽不换行空格
        | 0x1D173..=0x1D17A // 乐谱格式控制符
        | 0xE0001 | 0xE0020..=0xE007F // 语言标签
    )
}

/// 目标流与录入侧共用的文本清洗：先剔控制字符与隐形格式字符，再做 NFC 归一。
///
/// 顺序很重要：先删掉夹在中间的 ZWSP / 软连字符，`e` + U+0301 这类组合序列才
/// 不会被隔开，NFC 才能把它们合成 `é`。两处共用这一个函数，输入法给出组合
/// 形式时逐字比对才不会从那里起全部错位。
fn normalized_text(text: &str) -> String {
    text.chars()
        .filter(|ch| is_target_char(*ch))
        .collect::<String>()
        .nfc()
        .collect()
}

/// 从文章行拆出目标字符流。过滤规则只此一处。
pub fn target_stream(lines: &[String]) -> TargetStream {
    let mut target = Vec::new();
    let mut text = String::new();
    let mut byte_of = Vec::new();
    for (li, line) in lines.iter().enumerate() {
        if li > 0 {
            text.push('\n');
        }
        for ch in normalized_text(line).chars() {
            byte_of.push(text.len());
            text.push(ch);
            target.push(ch);
        }
    }
    TargetStream {
        target,
        text,
        byte_of,
    }
}

/// [`Session::error_units`] 的结果记忆：`(提示粒度, 错误位置表, 结果)`。
type ErrorUnitsMemo = (HintMode, Vec<usize>, Vec<String>);

/// 一次跟打练习的完整状态。
pub struct Session {
    /// 全部待打字符 (已剔除换行)。
    pub target: Vec<char>,
    /// 与 `target` 等长的逐字状态。
    pub states: Vec<CharState>,
    /// 供文章区逐字着色的展示文本，与 `target` 同源 (见 [`target_stream`])。
    pub text: String,
    /// 每个目标字符在 `text` 里的字节偏移，与 `target` 等长。
    pub byte_of: Vec<usize>,
    /// 当前待打位置。
    pub pos: usize,
    pub stats: TypingStats,
    /// 「自动空格」(设置页「打字 → 自动空格」)：打开后目标里的空白位置不用打，
    /// 同步时直接算完成 (见 [`Self::sync_from_text`])。
    auto_space: bool,
    /// 这次同步算出来的、要补进录入框的空白 (见 [`Self::take_pending_auto_space`])。
    auto_fill: String,
    /// 是否已经开始 (第一处输入或第一下实按键之后)。
    started: bool,
    finished: Option<Instant>,
    /// 「刚打完」的边沿信号：[`Self::maybe_finish`] 置位，界面取走一次就清
    /// (见 [`Self::take_just_finished`])。完成播报只该在**转成完成的那一下**响，
    /// 打完之后的每一次输入变化都重弹是 bug。
    just_finished: bool,
    /// 已经判定过的位置 (避免输入法预编辑文本反复计错)。
    tallied: Vec<bool>,
    /// 判定出错的位置，按判定先后排列 —— 常错字词要按「什么时候打错的」排，
    /// 而不是按它在文章里的位置。
    error_order: Vec<usize>,
    /// 累计的活跃时长，暂停的时段不计入。
    active: Duration,
    /// 当前这段活跃时长的起点；`None` 表示暂停中。
    active_since: Option<Instant>,
    /// 暂停意图 ([`Self::set_paused`] 的最近一次请求)。`begin_active` 只认它：
    /// 否则失焦后输入法上屏带来的那一次文本同步会把表悄悄拉起来。
    paused: bool,
    /// [`Self::error_units`] 的结果记忆：结果只由 (提示粒度, 错误位置表) 决定，
    /// 两者都没变就不再整篇重切 (渲染每帧都要这份列表)。换码表时作废。
    ///
    /// 用普通 `Option` 而不是 `RefCell`：`error_units` 改成 `&mut self` 后，缓存
    /// 只在独占借用下读写，不会出现「算缓存时又回头读缓存」的双重借用 panic。
    error_units_cache: Option<ErrorUnitsMemo>,
    dict: Option<Arc<RimeDict>>,
}

impl Session {
    pub fn from_lines(lines: &[String]) -> Self {
        let stream = target_stream(lines);
        let states = vec![CharState::Pending; stream.target.len()];
        let tallied = vec![false; stream.target.len()];
        Self {
            target: stream.target,
            states,
            text: stream.text,
            byte_of: stream.byte_of,
            pos: 0,
            stats: TypingStats::default(),
            auto_space: false,
            auto_fill: String::new(),
            started: false,
            finished: None,
            just_finished: false,
            tallied,
            error_order: Vec::new(),
            active: Duration::ZERO,
            active_since: None,
            paused: false,
            error_units_cache: None,
            dict: None,
        }
    }

    /// 绑定码表。码表只用于提示，绑定与否都不影响判定。
    pub fn attach_dict(&mut self, dict: Arc<RimeDict>) {
        self.dict = Some(dict);
        // 单元的切分与收录都看码表，换了表记忆就不作数了。
        self.error_units_cache = None;
    }

    pub fn is_finished(&self) -> bool {
        self.finished.is_some()
    }

    /// 是否正在计时 (已开始、未完成且没有暂停)。
    pub fn is_counting(&self) -> bool {
        self.started && self.finished.is_none() && self.active_since.is_some()
    }

    /// 录入已经开始但被暂停：输入框失焦或窗口不在前台，此时用时不计。
    pub fn is_paused(&self) -> bool {
        self.started && self.finished.is_none() && self.active_since.is_none()
    }

    /// 这一轮是否已经开打：出现过一次输入或一下实按键。
    ///
    /// 打字页的 Tab 切换文章只认它 (见 [`crate::app::AppView`])：还没开打、或者已经
    /// 打完时才允许换文章，打到一半按 Tab 不换。
    pub fn has_started(&self) -> bool {
        self.started
    }

    /// 当前待打字符。
    pub fn current_char(&self) -> Option<char> {
        self.target.get(self.pos).copied()
    }

    /// 当前位置的练习单元：文字 (字或词) + 它的全部编码 + 重码。
    ///
    /// 最短模式按当前字查，字本身不在码表里时退回以它开头的最长词；最长模式先按
    /// 码表做最大匹配取词，取不到再退回单字。两种模式下文字与编码都来自同一次
    /// 查询，保证界面上「白字」与「蓝字」永远配套。
    pub fn current_hint(&self, mode: HintMode) -> Option<Hint> {
        let (text, codes) = match self.dict.as_ref() {
            Some(dict) => dict.unit_at(&self.target, self.pos, mode == HintMode::Longest)?,
            // 还没加载码表时只给出当前字，编码留空。
            None => (self.current_char()?.to_string(), Vec::new()),
        };
        let others = match self.dict.as_ref() {
            Some(dict) if !codes.is_empty() => {
                let mut seen: HashSet<&str> = HashSet::new();
                seen.insert(text.as_str());
                let mut out: Vec<String> = Vec::new();
                'collect: for code in &codes {
                    for other in dict.lookup(code) {
                        if seen.insert(other) {
                            out.push(other.to_string());
                        }
                        if out.len() >= 24 {
                            break 'collect;
                        }
                    }
                }
                out
            }
            _ => Vec::new(),
        };
        Some(Hint {
            text,
            codes,
            others,
        })
    }

    /// 常错字词：按当前提示粒度切分整篇文章，收录其中打错过的单元。
    ///
    /// 最短模式以单字为单位，最长模式按码表做最大匹配分词 —— 与 [`Self::current_hint`]
    /// 是同一套切分，所以「收录的是字还是词」跟着工具条上那对最短 / 最长走。两种模式
    /// 都只收录当前码表里有的单元 (没绑定码表时一个都不收)，也不统计错误数量：列表里
    /// 每个单元出现一次，**按加入顺序排** (第一次被判错的时间，新加入的在末尾)，
    /// 而不是按它在文章里的位置 —— 界面把新的摆在左边就是靠这个顺序。
    ///
    /// 结果按 (提示粒度, 错误位置表) 记忆：侧栏每帧都要这份列表，而它只在判出
    /// 新错误、换码表、重来时才真的变 (见 [`Self::error_units_cache`])。
    pub fn error_units(&mut self, mode: HintMode) -> Vec<String> {
        if let Some((cached_mode, cached_order, cached)) = self.error_units_cache.as_ref()
            && *cached_mode == mode
            && *cached_order == self.error_order
        {
            return cached.clone();
        }
        let out = self.compute_error_units(mode);
        self.error_units_cache = Some((mode, self.error_order.clone(), out.clone()));
        out
    }

    fn compute_error_units(&self, mode: HintMode) -> Vec<String> {
        // 位置 -> 它是第几个被判错的，没判过错的是 `None`。
        let mut rank: Vec<Option<u32>> = vec![None; self.target.len()];
        for (order, pos) in self.error_order.iter().enumerate() {
            rank[*pos] = Some(order as u32);
        }

        let mut found: Vec<(u32, String)> = Vec::new();
        let mut i = 0;
        while i < self.target.len() {
            let len = self.unit_len_at(i, mode);
            // 单元里只要有一个位置判过错，整个单元就算错；它的先后取最早那次。
            let key = (i..i + len).filter_map(|pos| rank[pos]).min();
            if let Some(key) = key {
                let unit: String = self.target[i..i + len].iter().collect();
                if self.unit_in_dict(&unit) {
                    found.push((key, unit));
                }
            }
            i += len;
        }

        found.sort_by_key(|(key, _)| *key);
        let mut out: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for (_, unit) in found {
            if seen.insert(unit.clone()) {
                out.push(unit);
            }
        }
        out
    }

    /// 位置 `pos` 起的练习单元占几个字符。
    ///
    /// 与 [`Self::current_hint`] 共用 [`RimeDict::unit_at`] 的回退规则 —— 两种模式
    /// 都以「界面上圈出多大的高亮」为准切分，侧栏常错字词与文章区高亮才对得上：
    /// 最短模式下单字不在码表时回退「以它开头的最长词」，单元长度跟着变成词长。
    fn unit_len_at(&self, pos: usize, mode: HintMode) -> usize {
        self.dict
            .as_ref()
            .and_then(|dict| dict.unit_at(&self.target, pos, mode == HintMode::Longest))
            .map(|(text, _)| text.chars().count())
            .unwrap_or(1)
    }

    /// 单元 (单字或词) 是否在当前码表里；没有绑定码表时一律不算。
    fn unit_in_dict(&self, unit: &str) -> bool {
        self.dict
            .as_ref()
            .is_some_and(|dict| dict.contains_unit(unit))
    }

    /// 用输入框 (可带系统输入法) 里的整段文字同步状态。
    ///
    /// 这个方法刻意做成「无记忆」的：每次都按当前文字重算逐字状态与正确/错误计数，
    /// 因此输入法的预编辑文本反复变化也不会留下假的错误。真正会累计的只有
    /// 「已经判定过的错误位置」，判定条件是用户已经打到下一个字 (或整篇打完)。
    ///
    /// **击键 / 退格不在这里算** —— 它们是界面旁听真实按键记下来的
    /// (见 [`Self::note_key`] 与 [`crate::typing::keys`])，这个方法只管按位置的判定。
    ///
    /// 打开「自动空格」时 ([`Self::set_auto_space`])，**目标里的空白位置不消耗输入**：
    /// 走到它就算完成，所以用户不必为空格按键 (自己动手打了空格也只是把那个字符
    /// 消耗掉)。换行本来就不在目标流里 (见 [`target_stream`] 与 `target` 的过滤)，
    /// 这个开关实际只管空格、全角空格这类字符。
    ///
    /// 不论开不开「自动空格」，**打对的空白位置都不计入正确字数**：空格与全角空格这类
    /// 字符只是把它自己打上去，不能当成「打对了一个字」(见 [`TypingStats::correct_chars`])。
    /// 打错一个空白位置仍照常算错误位置，所以这个口径与开关无关 —— 中途切开关不会跳数。
    pub fn sync_from_text(&mut self, text: &str) {
        let now = Instant::now();
        let typed: Vec<char> = normalized_text(text).chars().collect();
        let n = typed.len();
        if n > 0 {
            self.started = true;
            self.begin_active(now);
        }

        // 「正确」只数非空白的目标位置 (空格 / 全角空格打对了也不进这个数)，
        // 「错误」照旧数所有打错的位置 —— 正确率的分母是两者之和 (非空白正确 + 打错)，
        // 打对的空白位置不进分子也不进分母。
        let mut correct = 0u64;
        let mut wrong = 0u64;
        // (目标下标, 它在输入里的下标)：判定时机要等整段走完才知道，先记着。
        let mut mismatches: Vec<(usize, usize)> = Vec::new();
        let mut consumed = 0usize;
        let mut i = 0usize;
        // 末尾那一段「程序该补的空格」从哪个目标下标开始；遇到别的东西就作废。
        let mut run_start: Option<usize> = None;

        while i < self.target.len() {
            // 自动空格：目标里的空白不消耗输入，遇到就算完成。
            if self.auto_space && self.target[i].is_whitespace() {
                if consumed < n && typed[consumed].is_whitespace() {
                    // 用户自己把空格打出来了：照常消耗掉这一次输入，但**不算正确字数**
                    // (打对的空白位置一律不计，口径与开关无关)。
                    consumed += 1;
                    run_start = None;
                } else if run_start.is_none() {
                    run_start = Some(i);
                }
                self.states[i] = CharState::Correct;
                i += 1;
                continue;
            }
            if consumed >= n {
                break;
            }
            run_start = None;
            if typed[consumed] == self.target[i] {
                self.states[i] = CharState::Correct;
                // 打对的空白位置不计入正确字数：空格 / 全角空格只是把它自己打上去，
                // 不算「打对了一个字」。打错一个空白位置照旧进 wrong。
                if !self.target[i].is_whitespace() {
                    correct += 1;
                }
            } else {
                self.states[i] = CharState::Wrong;
                wrong += 1;
                mismatches.push((i, consumed));
            }
            consumed += 1;
            i += 1;
        }
        for pending in self.states.iter_mut().skip(i) {
            *pending = CharState::Pending;
        }

        // 判定时机：用户已经打到下一个字 (或整篇打完) 才算一次错误。
        // 预编辑期间平台不发 `InputEvent::Change`，未上屏的预编辑字符不会走到这里；
        // 这条延迟是第二道防线，防的是任何路径下中间态文字被同步进来时误判。
        let walked_to_end = i >= self.target.len();
        let all_matched = mismatches.is_empty();
        for (at, typed_at) in mismatches {
            if (typed_at + 1 < n || walked_to_end) && !self.tallied[at] {
                self.tallied[at] = true;
                self.error_order.push(at);
                self.stats.error_positions += 1;
            }
        }

        // 该补进录入框的空白：只在「用户敲下的全都对上了、而且都被这一趟消费完」
        // 时才算 —— 这样补的一定是**接在录入框末尾**的那一段，界面插到光标处就行，
        // 不会改动用户已经敲的内容；输入法还在预编辑时更不能碰 (预编辑的字符通常
        // 对不上目标，这条门槛正好把它挡住)。
        self.auto_fill.clear();
        if self.auto_space
            && n > 0
            && consumed == n
            && all_matched
            && let Some(start) = run_start
        {
            self.auto_fill = self.target[start..i].iter().collect();
        }

        self.stats.correct_chars = correct;
        self.stats.wrong_chars = wrong;
        self.pos = i;
        self.maybe_finish(now);
    }

    /// 界面旁听到一下真实按键，记进账里 (只监听、不拦截，见 [`crate::typing::keys`])。
    ///
    /// **计时与计数同起**：第一下实按键就开始跑表 —— 拼音的第一个编码键也在计时里，
    /// 否则那几下按键既没计时也没归属。退格只跟「已经开始」的会话算数，打完
    /// ([`Self::is_finished`]) 之后的按键一律不再记：表已经停了，记了就只是凭空
    /// 拉高击键数。
    ///
    /// 界面在调用之前已经过了一道「在打」的门 (窗口在前台 && 在打字页 && 焦点在
    /// 录入框，与计时同一组条件)，所以暂停期间、设置页上的按键到不了这里。
    pub fn note_key(&mut self, kind: KeyKind, now: Instant) {
        if self.finished.is_some() {
            return;
        }
        match kind {
            KeyKind::Char => {
                self.started = true;
                self.begin_active(now);
                self.stats.keys += 1;
            }
            KeyKind::Backspace => {
                if self.started {
                    self.stats.backspaces += 1;
                }
            }
            KeyKind::Other => {}
        }
    }

    /// 打开 / 关闭「自动空格」。
    ///
    /// 只改规则本身，不重算状态 —— 调用方紧接着再 [`Self::sync_from_text`] 一次。
    /// 界面上这个开关来自设置页「打字 → 自动空格」，最终是否打开由 `AppView` 按
    /// 文章字词模式算好后写进来。
    pub fn set_auto_space(&mut self, on: bool) {
        self.auto_space = on;
    }

    /// 取走「该补进录入框的空白」(没有就是空串)。
    ///
    /// 引擎只在「用户敲下的全都对上了、而且都被这一趟消费完」时才给值，所以这一段
    /// 必定接在录入框末尾；界面把它插进光标处，录入框与文章区看起来才一致。
    pub fn take_pending_auto_space(&mut self) -> String {
        std::mem::take(&mut self.auto_fill)
    }

    /// 暂停或恢复计时。
    ///
    /// 输入框失焦、窗口退到后台时调用 `set_paused(true, ..)`：把这一段活跃时长
    /// 折叠进累计值，之后 [`Self::elapsed`] 便不再增长；重新聚焦、回到前台后调用
    /// `set_paused(false, ..)` 接着计。**这是计时的唯一开关** —— 文本同步与按键
    /// 只负责「想开始」，开不开得起来由这里的暂停意图说了算 (见 [`Self::begin_active`])。
    pub fn set_paused(&mut self, paused: bool, now: Instant) {
        self.paused = paused;
        if paused {
            self.fold_active(now);
            return;
        }
        self.begin_active(now);
    }

    /// 累计的活跃时长 (不含暂停的时段)。
    pub fn elapsed(&self, now: Instant) -> Duration {
        match self.active_since {
            Some(since) => self.active + now.saturating_duration_since(since),
            None => self.active,
        }
    }

    pub fn metrics(&self, now: Instant) -> Metrics {
        Metrics::compute(&self.stats, self.elapsed(now), self.pos, self.target.len())
    }

    /// 重置成绩并回到开头，文章与码表保持不变。
    pub fn reset(&mut self) {
        self.states.iter_mut().for_each(|s| *s = CharState::Pending);
        self.tallied.iter_mut().for_each(|t| *t = false);
        self.error_order.clear();
        self.error_units_cache = None;
        self.pos = 0;
        self.stats = TypingStats::default();
        self.auto_fill.clear();
        self.started = false;
        self.finished = None;
        self.just_finished = false;
        self.active = Duration::ZERO;
        self.active_since = None;
    }

    /// 进入活跃状态 (已开始且未完成时才启动计时)。
    ///
    /// **只有暂停意图是「不暂停」时才真的开表**：文本同步 ([`Self::sync_from_text`])
    /// 与第一下实按键 ([`Self::note_key`]) 都只是「想开始」，不能越过
    /// [`Self::set_paused`] 的暂停意图 —— 否则失焦后输入法上屏带来的那一次同步
    /// 会把已经折起来的表又悄悄拉起来 (用时在后台悄悄增长)。
    fn begin_active(&mut self, now: Instant) {
        if self.paused {
            return;
        }
        if self.active_since.is_none() && self.started && self.finished.is_none() {
            self.active_since = Some(now);
        }
    }

    /// 把当前这段活跃时长折叠进累计值。
    fn fold_active(&mut self, now: Instant) {
        if let Some(since) = self.active_since.take() {
            self.active += now.saturating_duration_since(since);
        }
    }

    fn maybe_finish(&mut self, now: Instant) {
        if self.pos >= self.target.len() {
            // 目标为空时不算「完成」—— 空文章不该弹「完成！速度 0 字/分」。
            if self.finished.is_none() && !self.target.is_empty() {
                self.fold_active(now);
                self.finished = Some(now);
                self.just_finished = true;
            }
        } else if self.finished.take().is_some() {
            // 打完之后又改短了 (回删重看、清空重打)：撤销「完成」，计时与记账
            // 重新开放 —— 那是一段新练习的开始，不是交卷后的闲笔。
            self.just_finished = false;
            self.begin_active(now);
        }
    }

    /// 「刚打完」的边沿信号：取一次就清。
    ///
    /// 界面拿它把「完成」播报限制在**转成完成的那一下**：打完之后的每一次输入
    /// 变化都重弹播报是 bug，回改后重新打完则再报一次 (那是新的一次完成)。
    pub fn take_just_finished(&mut self) -> bool {
        std::mem::take(&mut self.just_finished)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rime::dict::parse_rime_dict_yaml;
    use std::path::PathBuf;

    fn session(text: &str) -> Session {
        let lines: Vec<String> = text.lines().map(str::to_string).collect();
        Session::from_lines(&lines)
    }

    #[test]
    fn target_stream_keeps_offsets_aligned_with_the_text() {
        // 多行 + 行内脏字符：过滤规则只在 target_stream 一处。
        let lines = vec!["ab\tc".to_string(), String::new(), "德\r\n好".to_string()];
        let stream = target_stream(&lines);
        assert_eq!(
            stream.target,
            vec!['a', 'b', 'c', '德', '好'],
            "剔除 \\r / \\n / \\t"
        );
        assert_eq!(stream.text, "abc\n\n德好", "行间补 \\n，空行保留");
        assert_eq!(stream.byte_of.len(), stream.target.len());
        // 每个偏移都必须落在 text 的字符边界上，且指向同一个字符。
        for (i, &byte) in stream.byte_of.iter().enumerate() {
            let ch = stream.text[byte..]
                .chars()
                .next()
                .expect("偏移要指向一个字符");
            assert_eq!(ch, stream.target[i], "第 {i} 个字符的偏移错了");
        }
    }

    #[test]
    fn session_carries_the_same_stream_as_target_stream() {
        // 文章区逐字着色用 session.text / session.byte_of，它们必须与
        // session.target 同源 —— 改了过滤规则两处要一起变。
        let lines = vec!["工 期".to_string(), "式\t恭".to_string()];
        let s = Session::from_lines(&lines);
        let stream = target_stream(&lines);
        assert_eq!(s.target, stream.target);
        assert_eq!(s.text, stream.text);
        assert_eq!(s.byte_of, stream.byte_of);
    }

    /// ZWSP / 软连字符 / 中段 BOM 这类隐形字符不进目标流，否则进度会卡在一个
    /// 打不出来的位置上。
    #[test]
    fn invisible_format_characters_are_not_targets() {
        let lines = vec!["甲\u{200B}乙\u{00AD}丙\u{FEFF}丁".to_string()];
        let stream = target_stream(&lines);
        assert_eq!(stream.target, vec!['甲', '乙', '丙', '丁']);
        assert_eq!(stream.text, "甲乙丙丁");

        let mut s = Session::from_lines(&lines);
        s.sync_from_text("甲");
        assert_eq!(s.pos, 1);
        s.sync_from_text("甲乙丙丁");
        assert_eq!(s.pos, 4);
        assert!(s.is_finished());
    }

    /// 非 BMP 字符 (emoji) 占 4 个字节，目标流与字节偏移都要按字符边界走。
    #[test]
    fn target_stream_handles_non_bmp_and_crlf() {
        let lines = vec!["😀a".to_string(), "甲\r".to_string()];
        let stream = target_stream(&lines);
        assert_eq!(stream.target, vec!['😀', 'a', '甲']);
        assert_eq!(stream.text, "😀a\n甲");
        assert_eq!(stream.byte_of, vec![0, 4, 6], "按 UTF-8 字节偏移");
    }

    /// 录入侧的 CRLF 与零宽连接符都被清洗掉，不挡进度。
    #[test]
    fn sync_from_text_ignores_crlf_and_zero_width_joiners() {
        let mut s = session("甲");
        s.sync_from_text("甲\r\n");
        assert_eq!(s.pos, 1);
        assert!(s.is_finished());
        let mut s = session("甲");
        s.sync_from_text("\u{200D}甲");
        assert_eq!(s.pos, 1, "ZWJ 不该占一个目标位置");
    }

    /// 常错字词的切分与高亮共用同一套单元：最短模式按单字，最长模式按词。
    #[test]
    fn error_units_use_the_same_unit_split_as_hints() {
        let mut s = session("工期");
        s.attach_dict(dict());
        s.sync_from_text("x");
        s.sync_from_text("xx");
        assert_eq!(s.error_units(HintMode::Shortest), vec!["工", "期"]);
        assert_eq!(s.error_units(HintMode::Longest), vec!["工期"]);
    }

    /// 文章与输入法给出不同的组合形式时按 NFC 比：`e` + U+0301 与 `é` 是同一个字。
    #[test]
    fn combining_forms_are_normalized_on_both_sides() {
        // 文章是分解形式，用户输入预组合形式。
        let mut s = Session::from_lines(&["e\u{0301}".to_string()]);
        s.sync_from_text("\u{00E9}");
        assert_eq!(s.states[0], CharState::Correct);
        assert_eq!(s.pos, 1);
        assert!(s.is_finished());

        // 反过来也一样：文章预组合，输入法给分解形式。
        let mut s = Session::from_lines(&["\u{00E9}".to_string()]);
        s.sync_from_text("e\u{0301}");
        assert_eq!(s.states[0], CharState::Correct);
        assert_eq!(s.pos, 1);
    }

    #[test]
    fn is_target_char_rejects_control_and_invisible_only() {
        assert!(is_target_char('工'));
        assert!(is_target_char(' '));
        assert!(is_target_char('\u{00E9}'));
        for ch in [
            '\n', '\r', '\t', '\u{200B}', '\u{00AD}', '\u{FEFF}', '\u{200D}',
        ] {
            assert!(!is_target_char(ch), "{ch:?}");
        }
    }

    fn dict_with(yaml: &str) -> Arc<RimeDict> {
        Arc::new(
            RimeDict::from_entries("t".into(), PathBuf::from("<t>"), parse_rime_dict_yaml(yaml))
                .expect("建表"),
        )
    }

    fn dict() -> Arc<RimeDict> {
        dict_with(
            "---\nname: t\ncolumns:\n  - code\n  - text\n...\na\t工\na\t戈\naaad\t工期\nadwe\t期\n",
        )
    }

    #[test]
    fn hint_follows_the_unit_and_the_mode() {
        let mut s = session("工期");
        let bare = s
            .current_hint(HintMode::Shortest)
            .expect("没有码表也给当前字");
        assert_eq!(bare.text, "工");
        assert!(bare.codes.is_empty(), "没有码表时编码留空");
        s.attach_dict(dict());

        let short = s.current_hint(HintMode::Shortest).expect("有提示");
        assert_eq!(short.text, "工", "最短模式给单字");
        assert_eq!(short.codes, ["a"], "工 的编码是 a");
        assert_eq!(short.others, ["戈"], "a 这个码还有「戈」");

        let long = s.current_hint(HintMode::Longest).expect("有提示");
        assert_eq!(long.text, "工期", "最长模式给码表里最长的词");
        assert_eq!(long.codes, ["aaad"]);
        assert_eq!(long.char_len(), 2, "文章区要按词的长度圈高亮");

        // 越过后按新位置重算：第二个字没有更长的词，退回单字。
        s.sync_from_text("工");
        let long = s.current_hint(HintMode::Longest).expect("有提示");
        assert_eq!(long.text, "期");
        assert_eq!(long.codes, ["adwe"]);
    }

    #[test]
    fn longest_mode_falls_back_to_single_chars() {
        let mut s = session("戈期");
        s.attach_dict(dict());
        // 「戈期」不在码表里，最长模式退回单字。
        let hint = s.current_hint(HintMode::Longest).expect("有提示");
        assert_eq!(hint.text, "戈");
        assert_eq!(hint.codes, ["a"]);
    }

    #[test]
    fn words_report_their_own_candidates() {
        let mut s = session("工期");
        s.attach_dict(dict_with(
            "---\nname: t\ncolumns:\n  - code\n  - text\n...\naaad\t工期\naaad\t工期表\n",
        ));
        let hint = s.current_hint(HintMode::Longest).expect("有提示");
        assert_eq!(hint.text, "工期");
        assert_eq!(
            hint.others,
            ["工期表"],
            "词也要给重码：共用 aaad 的其他条目"
        );
    }

    #[test]
    fn syncs_from_text_and_counts_settled_errors() {
        let mut s = session("abc");
        // 输入法预编辑：先出现一个还不确定的字符，不计错。
        s.sync_from_text("x");
        assert_eq!(s.stats.error_positions, 0, "只有一个字时还不判定");
        assert_eq!(s.stats.wrong_chars, 1);
        // 用户继续输入，第一个字被判定为错。
        s.sync_from_text("xc");
        assert_eq!(s.stats.error_positions, 1);
        // 退格把两个字都删掉 (退格数由界面旁听按键记，见 note_key)。
        s.sync_from_text("");
        assert_eq!(s.stats.backspaces, 0, "按位置这一套不推退格");
        assert_eq!(s.pos, 0);
        assert_eq!(s.states[0], CharState::Pending);
        // 全部打对。
        s.sync_from_text("abc");
        assert!(s.is_finished());
        assert_eq!(s.stats.correct_chars, 3);
        assert_eq!(s.stats.wrong_chars, 0);
        let m = s.metrics(std::time::Instant::now());
        assert!((m.accuracy - 1.0).abs() < 1e-6);
    }

    /// 「自动空格」：目标里的空格不用打 —— 光标直接落到下一个字上，程序也不替它
    /// 记任何按键 (击键账只认用户真按下的键，见 note_key)。
    #[test]
    fn auto_space_skips_whitespace_without_keystrokes() {
        let mut s = session("工 期");
        s.set_auto_space(true);
        s.note_key(KeyKind::Char, Instant::now());
        s.sync_from_text("工");
        assert_eq!(
            s.states,
            vec![CharState::Correct, CharState::Correct, CharState::Pending],
            "空格自动完成，后面的「期」还是待打"
        );
        assert_eq!(s.pos, 2, "光标越过空格，落在「期」上");
        assert_eq!(s.stats.keys, 1, "用户只按了「工」那一下");
        assert_eq!(s.stats.backspaces, 0, "自动完成的空格不能算成退格");
        assert_eq!(s.stats.correct_chars, 1, "自动完成的不计入正确字数");

        s.sync_from_text("工期");
        assert_eq!(s.states, vec![CharState::Correct; 3]);
        assert!(s.is_finished());
    }

    /// 自动空格打开时，自己动手把空格打出来也只是把那个位置完成掉 ——
    /// 位置照旧越过，但**不计入正确字数** (打对的空白位置一律不计)，
    /// 那一下空格键也**不进击键账** (空格不在实按键之列)。
    #[test]
    fn auto_space_accepts_a_typed_space() {
        let mut s = session("工 期");
        s.set_auto_space(true);
        s.note_key(KeyKind::Char, Instant::now());
        s.sync_from_text("工 ");
        assert_eq!(
            s.states,
            vec![CharState::Correct, CharState::Correct, CharState::Pending]
        );
        assert_eq!(s.pos, 2);
        assert_eq!(s.stats.correct_chars, 1, "自己打的空格也不计入正确字数");
        assert_eq!(s.stats.wrong_chars, 0);
        assert_eq!(s.stats.keys, 1, "空格键不算实按键 (classify 会判成 Other)");
    }

    /// 不开自动空格时同一条口径：空格仍是必须打的目标字符，打对了也不计入正确字数
    /// —— 于是「正确字数」与开关无关，中途切开关不会跳数。
    #[test]
    fn typed_spaces_do_not_count_as_correct_without_auto_space() {
        let mut s = session("工 期");
        s.sync_from_text("工 期");
        assert!(s.is_finished());
        assert_eq!(s.states, vec![CharState::Correct; 3]);
        assert_eq!(s.stats.correct_chars, 2, "两个汉字算两次，空格不算");
        assert_eq!(s.stats.wrong_chars, 0);
        assert!(
            (s.metrics(Instant::now()).accuracy - 1.0).abs() < 1e-6,
            "全打对了正确率仍是 100%"
        );
    }

    /// 只有「打对」才不算数：空格位置上打错了照样算一个错误位置，
    /// 正确率的分母里还有它。
    #[test]
    fn a_mistyped_space_still_counts_as_an_error() {
        let mut s = session("工 期");
        s.sync_from_text("工x期");
        assert_eq!(s.stats.correct_chars, 2, "两个汉字打对了");
        assert_eq!(s.stats.wrong_chars, 1, "空格上打了个 x");
        assert_eq!(s.stats.error_positions, 1);
        assert!((s.metrics(Instant::now()).accuracy - 2.0 / 3.0).abs() < 1e-6);
    }

    /// 码长的分子是**总击键**：打完两个字按了两下键是 1.00，回改一次再加两下
    /// (退格 + 重打) 就是 4 / 2 = 2.00。
    #[test]
    fn code_length_follows_the_real_keystrokes() {
        let mut s = session("工期式");
        let now = Instant::now();
        s.note_key(KeyKind::Char, now);
        s.note_key(KeyKind::Char, now);
        s.sync_from_text("工期");
        assert!((s.metrics(now).code_len - 1.0).abs() < 1e-6);

        // 回改第二个字：退格，再重打一遍 (还没打完，第三篇「式」留着)。
        s.note_key(KeyKind::Backspace, now);
        s.sync_from_text("工");
        s.note_key(KeyKind::Char, now);
        s.sync_from_text("工期");
        assert_eq!(s.stats.keystrokes(), 4, "三下实按键 + 一下退格");
        assert!((s.metrics(now).code_len - 2.0).abs() < 1e-6);
    }

    /// 「开打」的判定：第一下实按键或第一段输入都算，退格不算，重来之后回到未开打。
    #[test]
    fn has_started_follows_input_keys_and_reset() {
        let mut s = session("工期");
        assert!(!s.has_started(), "还没输入也没按键");
        s.note_key(KeyKind::Backspace, Instant::now());
        assert!(!s.has_started(), "退格不算开打");
        s.note_key(KeyKind::Char, Instant::now());
        assert!(s.has_started());
        s.reset();
        assert!(!s.has_started(), "重来之后等下一次输入");
        s.sync_from_text("工");
        assert!(s.has_started(), "有输入就算开打");
    }

    /// 第一下实按键就开始跑表 —— 拼音的第一个编码键也在计时里。
    #[test]
    fn the_first_char_key_starts_the_clock() {
        let mut s = session("工期");
        assert!(!s.is_counting(), "还没开始");
        s.note_key(KeyKind::Char, Instant::now());
        assert!(s.is_counting(), "第一下实按键就开表");
        assert_eq!(s.stats.keys, 1);
    }

    /// 一个字都没打过时的退格、"其他键" (空格 / 回车 / 方向键 / 功能键) 都不进账。
    #[test]
    fn backspace_before_the_first_key_and_other_keys_are_ignored() {
        let mut s = session("工期");
        let now = Instant::now();
        s.note_key(KeyKind::Backspace, now);
        assert_eq!(s.stats.backspaces, 0, "还没开始，退格无处可退");
        s.note_key(KeyKind::Other, now);
        assert_eq!((s.stats.keys, s.stats.backspaces), (0, 0));
        assert!(!s.is_counting(), "其他键不启动计时");

        s.note_key(KeyKind::Char, now);
        s.note_key(KeyKind::Backspace, now);
        assert_eq!((s.stats.keys, s.stats.backspaces), (1, 1));
    }

    /// 打完之后的按键不再记：表已经停了，记了就只是凭空拉高击键数。
    #[test]
    fn keys_after_finishing_are_not_counted() {
        let mut s = session("工");
        let now = Instant::now();
        s.note_key(KeyKind::Char, now);
        s.sync_from_text("工");
        assert!(s.is_finished());
        s.note_key(KeyKind::Char, now);
        s.note_key(KeyKind::Backspace, now);
        assert_eq!((s.stats.keys, s.stats.backspaces), (1, 0));
    }

    /// 打完之后回改 (进度退回)：撤销「完成」，计时与记账重新开放 —— 那是
    /// 一段新练习的开始；重新打完则重新进入完成态。
    #[test]
    fn editing_after_finish_reopens_the_session() {
        let mut s = session("工期");
        let now = Instant::now();
        s.note_key(KeyKind::Char, now);
        s.note_key(KeyKind::Char, now);
        s.sync_from_text("工期");
        assert!(s.is_finished());
        let done = s.elapsed(now);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(s.elapsed(Instant::now()), done, "完成态下用时冻结");

        // 回删一个字：完成态撤销，计时重新走、按键重新记账。
        s.sync_from_text("工");
        assert!(!s.is_finished(), "进度退回就不再算打完");
        assert!(s.is_counting(), "回改后计时接着走");
        s.note_key(KeyKind::Backspace, now);
        s.note_key(KeyKind::Char, now);
        assert_eq!(s.stats.keystrokes(), 4, "回改的按键照常记账");

        s.sync_from_text("工期");
        assert!(s.is_finished(), "重新打完重新进入完成态");
    }

    /// 「刚打完」只报一次：取走即清，回改后重新打完再报一次。
    #[test]
    fn just_finished_fires_once_per_completion() {
        let mut s = session("工");
        s.sync_from_text("工");
        assert!(s.take_just_finished(), "刚打完报一次");
        assert!(!s.take_just_finished(), "再取就没有了");

        s.sync_from_text("工");
        assert!(!s.take_just_finished(), "没有新完成就不报");

        s.sync_from_text("");
        assert!(!s.take_just_finished(), "回改不算完成");
        s.sync_from_text("工");
        assert!(s.take_just_finished(), "重新打完再报一次");
    }

    /// 自动空格只完成「轮到了」的空格：再往后的字与空格一概不动
    /// (否则一开局整篇的空白就都变绿了)。
    #[test]
    fn auto_space_leaves_further_whitespace_pending() {
        let mut s = session("工 期 式");
        s.set_auto_space(true);
        s.sync_from_text("工");
        assert_eq!(s.states[1], CharState::Correct, "紧跟其后的空格自动完成");
        assert_eq!(s.states[2], CharState::Pending, "再往后的都不动");
        assert_eq!(s.states[3], CharState::Pending);
        assert_eq!(s.states[4], CharState::Pending);
    }

    /// 不开自动空格时行为与从前一致：空格必须自己打，少打一个后面就错位。
    #[test]
    fn without_auto_space_the_space_is_still_required() {
        let mut s = session("工 期");
        s.sync_from_text("工期");
        assert_eq!(
            s.states,
            vec![CharState::Correct, CharState::Wrong, CharState::Pending],
            "「期」打在了空格的位置上"
        );
        assert_eq!(s.pos, 2);
    }

    /// 自动空格不影响判定：真的打错字照样算错，也照样进常错字词的收录范围。
    #[test]
    fn auto_space_still_flags_real_mistakes() {
        let mut s = session("工 期");
        s.set_auto_space(true);
        s.sync_from_text("工x");
        assert_eq!(
            s.states,
            vec![CharState::Correct, CharState::Correct, CharState::Wrong]
        );
        assert_eq!(s.pos, 3);
        assert_eq!(s.stats.wrong_chars, 1);
        assert_eq!(s.stats.correct_chars, 1);
    }

    /// 目标以空格结尾时也要能打完 (收尾的空白不会被落下)。
    #[test]
    fn auto_space_finishes_on_a_trailing_space() {
        let mut s = session("工期 ");
        s.set_auto_space(true);
        s.sync_from_text("工期");
        assert!(s.is_finished(), "收尾的空格应当自动完成");
    }

    /// 关掉开关就回到老规矩：空格重新变成要打的字符。
    #[test]
    fn turning_auto_space_off_restores_the_old_rule() {
        let mut s = session("工 期");
        s.set_auto_space(true);
        s.sync_from_text("工");
        assert_eq!(s.pos, 2);
        s.set_auto_space(false);
        s.sync_from_text("工");
        assert_eq!(s.pos, 1, "关掉后光标停在空格上，等用户自己打");
        assert_eq!(s.states[1], CharState::Pending);
    }

    /// 「自动空格」要补进录入框的空白：用户敲对了前面那一串之后，把后面这段
    /// 空白交给界面插进光标处；取走一次就清空。
    #[test]
    fn auto_space_reports_the_whitespace_to_fill_in() {
        let mut s = session("工 期");
        s.set_auto_space(true);
        s.sync_from_text("工");
        assert_eq!(s.take_pending_auto_space(), " ", "该补一个空格");
        assert_eq!(s.take_pending_auto_space(), "", "取走一次就没了");

        // 用户自己把空格打上了，就没有要补的。
        s.sync_from_text("工 ");
        assert_eq!(s.take_pending_auto_space(), "");
        // 光标后面是字而不是空白，也没什么可补。
        s.sync_from_text("工期");
        assert_eq!(s.take_pending_auto_space(), "");
    }

    /// 连着几个空白一起补。
    #[test]
    fn auto_space_fills_a_whole_run_of_whitespace() {
        let mut s = session("工  期");
        s.set_auto_space(true);
        s.sync_from_text("工");
        assert_eq!(s.take_pending_auto_space(), "  ", "两个空格一起补");
    }

    /// 敲错了就不补：补出来的空白必须是「接在正确前缀后面」的那一段，
    /// 否则界面往光标处一插，就和用户已经敲的内容对不上了。
    #[test]
    fn auto_space_does_not_fill_after_a_mistake() {
        let mut s = session("工 期");
        s.set_auto_space(true);
        s.sync_from_text("x");
        assert_eq!(s.take_pending_auto_space(), "", "打错了先不补");
        // 改对了就补上。
        s.sync_from_text("工");
        assert_eq!(s.take_pending_auto_space(), " ");
    }

    /// 一个字都还没敲时不补 (否则清空录入框会被立刻塞回一段空白)。
    #[test]
    fn auto_space_does_not_fill_before_anything_is_typed() {
        let mut s = session("  工期");
        s.set_auto_space(true);
        s.sync_from_text("");
        assert_eq!(s.take_pending_auto_space(), "");
        assert_eq!(s.pos, 2, "光标越过开头两个空格，落在「工」上");
    }

    /// 开着自动空格时，程序补进去的空格既不算实按键、也不算退格 —— 录入框里凭空
    /// 多出 / 少掉一个字符不再影响击键账 (旧口径就是靠长度增量推的，会被它带偏)。
    #[test]
    fn auto_inserted_spaces_do_not_touch_the_key_counts() {
        let mut s = session("工 期");
        s.set_auto_space(true);
        s.note_key(KeyKind::Char, Instant::now());
        s.sync_from_text("工");
        assert_eq!(s.stats.keys, 1);
        // 界面把空格补进录入框：录入框里成了「工 」，但用户只按了一个键。
        s.sync_from_text("工 ");
        assert_eq!(s.stats.keys, 1, "补进去的空格不算敲的");
        assert_eq!(s.stats.backspaces, 0, "更不算退格");
        // 用户再敲「期」：录入框里是「工 期」，用户一共按了两个键。
        s.note_key(KeyKind::Char, Instant::now());
        s.sync_from_text("工 期");
        assert_eq!(s.stats.keys, 2);
        assert_eq!(s.stats.backspaces, 0);
        assert!(s.is_finished());
    }

    /// 中途切开关不会跳数：击键账与开关无关 (它只认真实按键)。
    #[test]
    fn toggling_auto_space_does_not_fabricate_keystrokes() {
        let mut s = session("工 期");
        let now = Instant::now();
        s.note_key(KeyKind::Char, now);
        s.sync_from_text("工");
        assert_eq!((s.stats.keys, s.stats.backspaces), (1, 0));
        // 开着开关时录入框里会多一个程序补的空格，再关掉它又少一个 ——
        // 长度一来一回，旧口径会记出一次退格，现在不动账。
        s.set_auto_space(true);
        s.sync_from_text("工 ");
        s.set_auto_space(false);
        s.sync_from_text("工");
        assert_eq!((s.stats.keys, s.stats.backspaces), (1, 0), "切开关不跳数");
    }

    /// 「重来」把击键与退格的账一并清掉。
    #[test]
    fn reset_clears_the_key_counts() {
        let mut s = session("工期");
        let now = Instant::now();
        s.note_key(KeyKind::Char, now);
        s.note_key(KeyKind::Backspace, now);
        assert_eq!(s.stats.keystrokes(), 2);
        s.reset();
        assert_eq!(s.stats.keystrokes(), 0);
        assert!(!s.is_counting(), "重来之后等下一次实按键重新开表");
    }

    #[test]
    fn positional_accuracy_uses_judged_positions() {
        let mut s = session("abc");
        s.sync_from_text("abx");
        let m = s.metrics(Instant::now());
        // 已判定 3 个位置，其中 1 个错。
        assert!((m.accuracy - 2.0 / 3.0).abs() < 1e-6);
        assert!((m.error_rate - 1.0 / 3.0).abs() < 1e-6);
        assert_eq!(m.error_keys, 1, "错误次数按判定过的错误位置算");
    }

    #[test]
    fn error_units_follow_the_hint_mode_and_the_dict() {
        // 码表里有「工」「期」两个字与「工期」这个词，没有「甲」。
        let mut s = session("工期甲");
        s.attach_dict(dict());
        s.sync_from_text("xxx");
        // 最短模式收录打错的单字；码表里没有的「甲」不收，也不带出错次数。
        assert_eq!(s.error_units(HintMode::Shortest), ["工", "期"]);
        // 最长模式按同一套切分收录打错的词。
        assert_eq!(s.error_units(HintMode::Longest), ["工期"]);
    }

    /// 最短模式下单字不在码表时回退「以它开头的最长词」，`error_units` 收的也该是
    /// 那个词 —— 与 `current_hint` 圈出的高亮范围一致，侧栏与文章区才对得上。
    #[test]
    fn error_units_shortest_falls_back_to_the_word_when_the_char_is_unknown() {
        // 码表里「乙」不是单字，但「乙期」是词；「期」是单字。
        let mut s = session("乙期x");
        s.attach_dict(dict_with(
            "---\nname: t\ncolumns:\n  - code\n  - text\n...\nadwe\t期\nxyz\t乙期\n",
        ));
        // 先看提示：`current_hint` 在位置 0 给的是「乙期」(2 字回退词)。
        let hint = s.current_hint(HintMode::Shortest).expect("有提示");
        assert_eq!(hint.text, "乙期", "最短模式回退到以它开头的最长词");
        // 再全部判错，error_units 收的也该是那个词。
        s.sync_from_text("xxx");
        assert_eq!(s.error_units(HintMode::Shortest), ["乙期"]);
    }

    /// 最长模式下词取不到时退回单字 —— `error_units` 的切分跟 `current_hint` 一样。
    #[test]
    fn error_units_longest_falls_back_to_single_chars_like_the_hint() {
        // 「戈期」不在码表里，最长模式退回单字「戈」(在码表里)。
        let mut s = session("戈期");
        s.attach_dict(dict());
        let hint = s.current_hint(HintMode::Longest).expect("有提示");
        assert_eq!(hint.text, "戈", "最长模式退回单字");
        s.sync_from_text("xx");
        assert_eq!(s.error_units(HintMode::Longest), ["戈", "期"]);
    }

    #[test]
    fn error_units_skip_positions_that_were_never_wrong() {
        let mut s = session("工期");
        s.attach_dict(dict());
        s.sync_from_text("工x");
        assert_eq!(s.error_units(HintMode::Shortest), ["期"]);
        // 词里错了一个字，这个词就是打错的词。
        assert_eq!(s.error_units(HintMode::Longest), ["工期"]);
    }

    #[test]
    fn error_units_follow_the_addition_order() {
        // 先打错第二个字，再回头打错第一个字：顺序按「什么时候打错的」，
        // 不是按它在文章里的位置 —— 界面把新加入的摆在左边就靠这条。
        let mut s = session("期工");
        s.attach_dict(dict());
        s.sync_from_text("期x");
        assert_eq!(s.error_units(HintMode::Shortest), ["工"]);
        s.sync_from_text("xx");
        assert_eq!(s.error_units(HintMode::Shortest), ["工", "期"]);
    }

    /// 结果记忆不得把新错误挡在外面：错误表一变、提示粒度一换都要重新算。
    /// 缓存改成普通 `Option` 后，`Session` 仍然可以跨线程传递 (回归守卫)。
    #[test]
    fn session_stays_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Session>();
    }

    #[test]
    fn error_units_cache_stays_fresh_across_updates() {
        let mut s = session("工期");
        s.attach_dict(dict());
        s.sync_from_text("工x");
        assert_eq!(s.error_units(HintMode::Shortest), ["期"]);
        assert_eq!(s.error_units(HintMode::Shortest), ["期"], "取多少次都一致");
        assert_eq!(
            s.error_units(HintMode::Longest),
            ["工期"],
            "换粒度走另一份结果"
        );

        s.sync_from_text("xx");
        assert_eq!(
            s.error_units(HintMode::Shortest),
            ["期", "工"],
            "新错误要进列表"
        );
        assert_eq!(s.error_units(HintMode::Longest), ["工期"]);
    }

    #[test]
    fn error_units_are_empty_without_a_dict() {
        let mut s = session("工期");
        s.sync_from_text("xx");
        assert!(
            s.error_units(HintMode::Shortest).is_empty(),
            "没有码表就不收录"
        );
        assert!(s.error_units(HintMode::Longest).is_empty());
    }

    #[test]
    fn pause_excludes_idle_time_from_the_clock() {
        let mut s = session("abc");
        // 还没开始输入时恢复计时不该启动时钟。
        s.set_paused(false, Instant::now());
        assert_eq!(s.elapsed(Instant::now()), Duration::ZERO);
        assert!(!s.is_paused(), "没开始过就谈不上暂停");

        s.sync_from_text("a");
        let t1 = Instant::now();
        s.set_paused(true, t1);
        let after_pause = s.elapsed(t1);
        std::thread::sleep(Duration::from_millis(30));
        assert!(!s.is_counting());
        assert!(s.is_paused(), "失焦后应报告暂停中");
        assert_eq!(
            s.elapsed(Instant::now()),
            after_pause,
            "暂停期间用时不应增长"
        );

        s.set_paused(false, Instant::now());
        assert!(s.is_counting(), "恢复后应继续计时");
        assert!(s.elapsed(Instant::now()) >= after_pause);
    }

    /// 暂停期间的文本同步与按键都不得把表重新拉起来 —— 计时的开关只归
    /// `set_paused` 管。失焦后输入法上屏带来的那一次同步正是这条路。
    #[test]
    fn paused_clock_survives_late_syncs_and_keys() {
        let mut s = session("abc");
        s.sync_from_text("a");
        let t1 = Instant::now();
        s.set_paused(true, t1);
        let frozen = s.elapsed(t1);

        s.sync_from_text("ab");
        assert!(s.is_paused(), "同步不得解除暂停");
        assert!(!s.is_counting());
        assert_eq!(
            s.elapsed(Instant::now()),
            frozen,
            "暂停中的同步不得计入用时"
        );

        s.note_key(KeyKind::Char, Instant::now());
        assert!(!s.is_counting(), "暂停中的按键不得开表");
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(s.elapsed(Instant::now()), frozen, "用时不该增长");

        s.set_paused(false, Instant::now());
        assert!(s.is_counting(), "回到前台接着计");
    }

    #[test]
    fn finish_freezes_the_clock() {
        let mut s = session("ab");
        s.sync_from_text("ab");
        assert!(s.is_finished());
        assert!(!s.is_counting(), "完成后不再计时");
        assert!(!s.is_paused(), "完成不算暂停");
        let done = s.elapsed(Instant::now());
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(s.elapsed(Instant::now()), done);
    }

    #[test]
    fn reset_clears_scores_and_the_clock() {
        let mut s = session("ab");
        s.sync_from_text("ax");
        s.reset();
        assert_eq!(s.pos, 0);
        assert_eq!(s.stats.keystrokes(), 0);
        assert_eq!(s.elapsed(Instant::now()), Duration::ZERO);
        assert_eq!(s.states[0], CharState::Pending);
        assert!(!s.is_counting());
        assert!(!s.is_paused());
    }
}
