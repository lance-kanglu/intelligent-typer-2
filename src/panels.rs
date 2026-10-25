//! 各页面的面板状态：文章编辑器、AI 面板、快捷设置、设置表单与码表面板。
//!
//! 这里只放「持有哪些控件、怎么从配置同步」的状态与构造；触发动作的方法仍挂在
//! [`AppView`] 上，从 app.rs 拆出来是为了让那个文件只留跨域的核心。

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::Instant;

use gpui_kit::*;
use gpui_kit_skeuomorph::{ChoiceCheckbox, ChoiceRadioGroup, GradientButton, GradientSelect};

use crate::app::AppView;
use crate::article::{Article, ArticleSource, OrderMode};
use crate::config::{
    AiCacheKey, AutoSpaceMode, Config, CurrentWordStyle, FontTier, InputHeightMode, Paths, UiConfig,
};
use crate::online::{self, Entry};
use crate::pages::articles::AnalysisRow;
use crate::pages::settings::PendingAi;
use crate::typing::HintMode;
use crate::ui::widgets::{AreaField, TextField};

/// 文章编辑器的统计快照：正文没变就不重算。
#[derive(Clone, Copy, Default)]
pub struct EditorStats {
    pub chars: usize,
    pub words: usize,
    pub paragraphs: usize,
    /// 一级字表 / 二级字表 / 其他汉字的百分比。
    pub percentages: (f32, f32, f32),
}

/// 文章页的编辑器状态。
pub struct ArticleEditor {
    pub title: TextField,
    pub content: AreaField,
    /// 当前编辑的是哪一篇；为空表示新文章。
    pub loaded_id: Option<String>,
    /// 上一次统计对应的正文；与当前正文相同就复用 `stats`。
    stats_source: String,
    stats: EditorStats,
}

impl ArticleEditor {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<AppView>) -> Self {
        let title = TextField::new(window, cx, "", "不可留空", false);
        // 正文框随内容长高：空的时候就是 8 行，粘进一整篇也不会憋在内部滚动条里。
        let content = AreaField::growing(window, cx, "", "在这里输入或粘贴文章内容", 8);
        Self {
            title,
            content,
            loaded_id: None,
            stats_source: String::new(),
            stats: EditorStats::default(),
        }
    }

    pub fn load(&mut self, article: &Article, window: &mut Window, cx: &mut App) {
        self.title.set(article.title.clone(), window, cx);
        self.content.set(article.content.clone(), window, cx);
        self.loaded_id = Some(article.id.clone());
        self.refresh_stats(cx);
    }

    pub fn clear(&mut self, window: &mut Window, cx: &mut App) {
        self.title.set("", window, cx);
        self.content.set("", window, cx);
        self.loaded_id = None;
        self.refresh_stats(cx);
    }

    /// 正文变化后重算字数、字词数、段数与成分；正文没变就直接返回。
    ///
    /// 统计要扫全篇，不能每帧都算 —— 长文章里每敲一个字都会重排一次界面。
    pub fn refresh_stats(&mut self, cx: &App) {
        let content = self.content.text(cx);
        if self.stats_source == content {
            return;
        }
        let article = Article::new("预览", content.clone(), ArticleSource::Imported);
        let composition = article.composition();
        self.stats = EditorStats {
            chars: article.char_count(),
            words: article.word_count(),
            paragraphs: article.paragraph_count(),
            percentages: composition.percentages(),
        };
        self.stats_source = content;
    }

    pub fn stats(&self) -> &EditorStats {
        &self.stats
    }

    pub fn title_text(&self, cx: &App) -> String {
        self.title.text(cx).trim().to_string()
    }

    pub fn content_text(&self, cx: &App) -> String {
        self.content.text(cx)
    }

    pub fn is_empty(&self, cx: &App) -> bool {
        self.title_text(cx).is_empty() && self.content_text(cx).trim().is_empty()
    }
}

/// 打字页「在线解释」的状态：当前字词、请求结果与缓存。
#[derive(Default)]
pub struct OnlinePanel {
    /// 当前查询对应的字词。
    pub query: String,
    pub status: OnlineStatus,
    pub entry: Option<Entry>,
    /// 标题以下解释内容的滚动位置。
    pub scroll: ScrollHandle,
    /// 查过的词条按字词缓存；也落盘到 `cache_dir`，重启后仍然有效。
    /// 内存侧只有 [`MEMORY_CACHE_MAX`] 条，超了按插入顺序淘汰。
    cache: HashMap<String, Entry>,
    cache_order: VecDeque<String>,
    cache_dir: PathBuf,
    /// 已进入防抖的字词与它第一次出现的时刻。
    pub(crate) pending: Option<(String, Instant)>,
    /// 请求序号：连续换字词时只认最后一次的结果。
    pub(crate) token: u64,
    /// 正在后台进行的请求序号；非空时不再发新请求，避免限流器后面排队积压。
    pub(crate) in_flight: Option<u64>,
}

/// 内存里最多留多少条释义；磁盘缓存另有总量上限。
const MEMORY_CACHE_MAX: usize = 512;

/// 「在线解释」的三种结果状态。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum OnlineStatus {
    #[default]
    Idle,
    Loading,
    Ready,
    Error(String),
}

impl OnlinePanel {
    pub(crate) fn new(cache_dir: PathBuf) -> Self {
        Self {
            cache_dir,
            ..Self::default()
        }
    }

    pub(crate) fn is_idle(&self) -> bool {
        matches!(self.status, OnlineStatus::Idle)
    }

    /// 先查内存，再查磁盘；命中的结果会重新放回内存。
    pub(crate) fn lookup(&mut self, query: &str) -> Option<Entry> {
        if let Some(entry) = self.cache.get(query).cloned() {
            return Some(entry);
        }
        let entry = online::load_cached(&self.cache_dir, query)?;
        self.remember(query, entry.clone());
        Some(entry)
    }

    /// 放进内存缓存并按上限淘汰最旧的。
    fn remember(&mut self, query: &str, entry: Entry) {
        if self.cache.insert(query.to_string(), entry).is_none() {
            self.cache_order.push_back(query.to_string());
        }
        while self.cache_order.len() > MEMORY_CACHE_MAX {
            let Some(oldest) = self.cache_order.pop_front() else {
                break;
            };
            self.cache.remove(&oldest);
        }
    }

    /// 清掉一个查询词的缓存 (内存 + 磁盘)，「重试」时用。
    pub(crate) fn forget(&mut self, query: &str) {
        self.cache.remove(query);
        self.cache_order.retain(|key| key != query);
        if let Err(error) = online::forget_cached(&self.cache_dir, query) {
            crate::applog::write(&format!("[错误] 删除释义缓存 ({query}) 失败：{error}"));
        }
    }

    /// 清空内存缓存；磁盘由 [`online::clear_cache`] 一并处理。
    pub(crate) fn clear_memory(&mut self) {
        self.cache.clear();
        self.cache_order.clear();
    }

    fn scroll_to_top(&self) {
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    /// 直接展示缓存里的结果；同时作废在途请求。
    pub(crate) fn show(&mut self, query: String, entry: Entry) {
        self.token = self.token.wrapping_add(1);
        self.query = query;
        self.entry = Some(entry);
        self.status = OnlineStatus::Ready;
        self.pending = None;
        self.scroll_to_top();
    }

    /// 开始一次查询，返回这次请求的序号。
    pub(crate) fn begin(&mut self, query: &str) -> u64 {
        self.token = self.token.wrapping_add(1);
        self.query = query.to_string();
        self.entry = None;
        self.status = OnlineStatus::Loading;
        self.pending = None;
        self.in_flight = Some(self.token);
        self.scroll_to_top();
        self.token
    }

    /// 字词刚变化：先把面板切到「正在查询」，真正的请求等防抖时间到了再发。
    pub(crate) fn queue(&mut self, query: &str) {
        self.token = self.token.wrapping_add(1);
        self.query = query.to_string();
        self.entry = None;
        self.status = OnlineStatus::Loading;
        self.pending = Some((query.to_string(), Instant::now()));
        self.scroll_to_top();
    }

    /// 请求结束：序号或字词已经过期就丢弃，避免旧响应覆盖新字词。
    pub(crate) fn finish(&mut self, token: u64, query: &str, result: Result<Entry, String>) {
        // 只清掉自己这一笔；reset 后又发起的新请求不能被旧结果放行。
        if self.in_flight == Some(token) {
            self.in_flight = None;
        }
        if self.token != token || self.query != query {
            return;
        }
        match result {
            Ok(entry) => {
                self.remember(query, entry.clone());
                if let Err(error) = online::save_cached(&self.cache_dir, query, &entry) {
                    crate::applog::write(&format!("[错误] 写入释义缓存失败 ({query})：{error}"));
                }
                self.entry = Some(entry);
                self.status = OnlineStatus::Ready;
                self.scroll_to_top();
            }
            Err(message) => {
                crate::applog::write(&format!("[错误] 查询在线解释失败 ({query})：{message}"));
                self.entry = None;
                self.status = OnlineStatus::Error(message);
            }
        }
    }

    /// 回到空闲状态；作废在途请求。
    pub(crate) fn reset(&mut self) {
        self.token = self.token.wrapping_add(1);
        self.query.clear();
        self.entry = None;
        self.status = OnlineStatus::Idle;
        self.pending = None;
        self.in_flight = None;
        self.scroll_to_top();
    }
}

/// 「AI 生成」面板。
pub struct AiPanel {
    pub provider: Entity<GradientSelect>,
    pub provider_names: Vec<String>,
    pub model: Entity<GradientSelect>,
    pub model_input: TextField,
    pub manual_model: bool,
    pub manual_check: Entity<ChoiceCheckbox>,
    /// 「手动输入模型名称」的禁用版：没有任何 AI 配置时顶上，只显示、不接操作。
    pub manual_check_disabled: Entity<ChoiceCheckbox>,
    pub keep_phrases: bool,
    pub keep_check: Entity<ChoiceCheckbox>,
    pub units: AreaField,
    pub tokenize_limit: TextField,
    /// 各配置从服务端取到的模型列表，按「接口地址 + API Key」缓存：
    /// 同名配置换了地址或 Key 时不会沿用旧名单。
    pub model_cache: HashMap<AiCacheKey, Vec<String>>,
    /// 当前配置的模型列表，和下拉框的选项保持一致；下拉回调靠它取名字。
    pub model_options: Vec<String>,
    /// 正在拉取模型列表的配置，避免同一份配置重复发请求。
    pub model_loading: HashSet<AiCacheKey>,
    /// 「获取」：只拉当前配置，不看缓存。
    pub refresh_button: Entity<GradientButton>,
    pub coverage: Entity<GradientSelect>,
    pub effort: Entity<GradientSelect>,
    pub topic: TextField,
    pub prompt: AreaField,
    pub tokenize_button: Entity<GradientButton>,
    pub generating: bool,
    /// 用户已经点了「取消生成」，等后台任务收尾。
    pub cancel_requested: bool,
}

/// 「分词上限」的默认值：目标字词最多保留多少个词。
pub const DEFAULT_TOKENIZE_LIMIT: usize = 200;

/// AI 面板里「配置」「模型」下拉的宽度。
const AI_SELECT_WIDTH: f32 = 220.;
/// AI 面板里「覆盖要求」「思考强度」下拉的宽度。
const AI_PARAM_SELECT_WIDTH: f32 = 160.;
/// 设置页五个「打字」下拉的宽度。
const SETTINGS_SELECT_WIDTH: f32 = 200.;

/// 在一组枚举值里找当前值的位置，找不到时用 `fallback`。
fn option_index<T: PartialEq>(options: &[T], current: &T, fallback: usize) -> usize {
    options
        .iter()
        .position(|option| option == current)
        .unwrap_or(fallback)
}

/// 生成一枚枚举下拉：`labels` 是显示文字，选中后把 `options` 里对应的值交给 `handler`。
fn enum_select<T, H>(
    cx: &mut Context<AppView>,
    weak: WeakEntity<AppView>,
    width: f32,
    options: Vec<T>,
    labels: Vec<&'static str>,
    selected: usize,
    handler: H,
) -> Entity<GradientSelect>
where
    T: Copy + 'static,
    H: Fn(&mut AppView, T, &mut Window, &mut Context<AppView>) + 'static,
{
    cx.new(move |_| {
        let weak = weak.clone();
        GradientSelect::new(px(width), labels)
            .selected(selected)
            .on_select(move |index, window, cx| {
                let Some(value) = options.get(index).copied() else {
                    return;
                };
                weak.update(cx, |this, cx| handler(this, value, window, cx))
                    .ok();
            })
    })
}

/// 「配置 / 模型」两个下拉；配置名列表也带回去，面板同步时要用。
fn ai_provider_selects(
    cx: &mut Context<AppView>,
    config: &Config,
    weak: WeakEntity<AppView>,
) -> (Vec<String>, Entity<GradientSelect>, Entity<GradientSelect>) {
    let provider_names: Vec<String> = config.ai.iter().map(|p| p.name.clone()).collect();
    let selected = provider_names
        .iter()
        .position(|name| name == &config.ui.ai_provider)
        .unwrap_or(0);
    let names_for_select = provider_names.clone();
    let provider = {
        let weak = weak.clone();
        cx.new(move |_| {
            GradientSelect::new(
                px(AI_SELECT_WIDTH),
                names_for_select.iter().map(|s| s.as_str()),
            )
            .placeholder("还没有 AI 配置")
            .selected(selected)
            .on_select(move |index, _, cx| {
                weak.update(cx, |this, cx| {
                    if let Some(provider) = this.config.ai.get(index) {
                        this.config.ui.ai_provider = provider.name.clone();
                        let name = provider.name.clone();
                        this.save_config(cx);
                        this.load_ai_models(name, cx);
                    }
                })
                .ok();
            })
        })
    };
    let model = {
        let weak = weak.clone();
        cx.new(move |_| {
            GradientSelect::new(px(AI_SELECT_WIDTH), Vec::<String>::new())
                .placeholder("暂无模型")
                .on_select(move |index, _, cx| {
                    weak.update(cx, |this, cx| {
                        if let Some(model) = this.ai.model_options.get(index).cloned() {
                            this.config.ui.ai_model = model;
                            this.save_config(cx);
                        }
                    })
                    .ok();
                })
        })
    };
    (provider_names, provider, model)
}

/// 手动输入模型名称：输入框，以及可操作与只读的两枚复选框。
fn ai_model_controls(
    window: &mut Window,
    cx: &mut Context<AppView>,
    config: &Config,
    weak: WeakEntity<AppView>,
) -> (TextField, Entity<ChoiceCheckbox>, Entity<ChoiceCheckbox>) {
    let model_input = TextField::new(
        window,
        cx,
        if config.ui.ai_manual_model {
            config.ui.ai_model.clone()
        } else {
            String::new()
        },
        "例如 deepseek-chat",
        false,
    );
    // 没有配置时展示这一枚只读的复选框；它的勾选状态跟着可操作的一枚走。
    let manual_check_disabled = cx.new(|cx| {
        ChoiceCheckbox::new(cx)
            .label("手动输入模型名称")
            .checked(config.ui.ai_manual_model)
            .disabled(true)
    });
    let manual_check = {
        let weak = weak.clone();
        let disabled = manual_check_disabled.clone();
        cx.new(move |cx| {
            ChoiceCheckbox::new(cx)
                .label("手动输入模型名称")
                .checked(config.ui.ai_manual_model)
                .on_change(move |checked, cx| {
                    disabled.update(cx, |check, cx| check.set_checked(checked, cx));
                    weak.update(cx, |this, cx| {
                        this.ai.manual_model = checked;
                        this.config.ui.ai_manual_model = checked;
                        if !checked {
                            this.ensure_model_selected(cx);
                        }
                        this.save_config(cx);
                        cx.notify();
                    })
                    .ok();
                })
        })
    };
    (model_input, manual_check, manual_check_disabled)
}

impl AiPanel {
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<AppView>,
        config: &Config,
        weak: WeakEntity<AppView>,
    ) -> Self {
        let (provider_names, provider, model) = ai_provider_selects(cx, config, weak.clone());
        let (model_input, manual_check, manual_check_disabled) =
            ai_model_controls(window, cx, config, weak.clone());
        let keep_check = {
            let weak = weak.clone();
            cx.new(move |cx| {
                ChoiceCheckbox::new(cx)
                    .label("保持整词")
                    .checked(true)
                    .on_change(move |checked, cx| {
                        weak.update(cx, |this, cx| {
                            this.ai.keep_phrases = checked;
                            cx.notify();
                        })
                        .ok();
                    })
            })
        };
        let tokenize_button = {
            let weak = weak.clone();
            cx.new(move |_| {
                GradientButton::new()
                    .label("分词")
                    .on_click(move |_, window, cx| {
                        weak.update(cx, |this, cx| this.tokenize_units(window, cx))
                            .ok();
                    })
            })
        };
        let refresh_button = {
            let weak = weak.clone();
            cx.new(move |_| {
                GradientButton::new()
                    .label("获取")
                    .on_click(move |_, _, cx| {
                        weak.update(cx, |this, cx| this.refresh_ai_models(cx)).ok();
                    })
            })
        };
        let units = AreaField::new(window, cx, "", "要练习的字词，以空格分隔词", 4);
        let tokenize_limit =
            TextField::new(window, cx, DEFAULT_TOKENIZE_LIMIT.to_string(), "200", false);
        let coverage = cx.new(|_| {
            GradientSelect::new(
                px(AI_PARAM_SELECT_WIDTH),
                crate::config::CoverageMode::all().map(|m| m.label()),
            )
            .selected(1)
        });
        let effort = cx.new(|_| {
            GradientSelect::new(
                px(AI_PARAM_SELECT_WIDTH),
                crate::config::ReasoningEffort::all().map(|e| e.label()),
            )
            .selected(1)
        });
        let topic = TextField::new(window, cx, "", "文章主题，可留空", false);
        let prompt = AreaField::new(
            window,
            cx,
            config.ui.default_prompt.clone(),
            "可用 {{主题}} 这样的占位符",
            6,
        );
        Self {
            provider,
            provider_names,
            model,
            model_input,
            manual_model: config.ui.ai_manual_model,
            manual_check,
            manual_check_disabled,
            keep_phrases: true,
            keep_check,
            units,
            tokenize_limit,
            model_cache: HashMap::new(),
            model_options: Vec::new(),
            model_loading: HashSet::new(),
            refresh_button,
            coverage,
            effort,
            topic,
            prompt,
            tokenize_button,
            generating: false,
            cancel_requested: false,
        }
    }
}

/// 打字页「快捷设置」的三组单选：文章字词、高亮字词、自动空格。
pub struct QuickSettings {
    pub order: Entity<ChoiceRadioGroup>,
    pub hint: Entity<ChoiceRadioGroup>,
    pub auto_space: Entity<ChoiceRadioGroup>,
    /// 上一次同步过的三项配置：面板开着时每帧都会调 `sync`，配置没变就不再
    /// 逐个 `update` 控件。
    synced: Cell<Option<(OrderMode, HintMode, AutoSpaceMode)>>,
}

impl QuickSettings {
    pub(crate) fn new(
        cx: &mut Context<AppView>,
        weak: WeakEntity<AppView>,
        config: &Config,
    ) -> Self {
        let order_index = option_index(&OrderMode::all(), &config.ui.order_mode, 0);
        let hint_index = option_index(&HintMode::all(), &config.ui.hint_mode, 0);
        let auto_space_index = option_index(&AutoSpaceMode::all(), &config.ui.auto_space, 0);

        let order = {
            let weak = weak.clone();
            cx.new(move |cx| {
                ChoiceRadioGroup::new(cx, OrderMode::all().map(|mode| mode.label()))
                    .selected(order_index)
                    .on_change(move |index, cx| {
                        let Some(mode) = OrderMode::all().get(index).copied() else {
                            return;
                        };
                        let window = cx.active_window();
                        let weak = weak.clone();
                        cx.defer(move |cx| {
                            let Some(window) = window else {
                                return;
                            };
                            let _ = window.update(cx, |_, window, cx| {
                                weak.update(cx, |this, cx| this.set_order_mode(mode, window, cx))
                                    .ok();
                            });
                        });
                    })
            })
        };
        let hint = {
            let weak = weak.clone();
            cx.new(move |cx| {
                ChoiceRadioGroup::new(cx, HintMode::all().map(|mode| mode.label()))
                    .selected(hint_index)
                    .on_change(move |index, cx| {
                        let Some(mode) = HintMode::all().get(index).copied() else {
                            return;
                        };
                        weak.update(cx, |this, cx| this.set_hint_mode(mode, cx))
                            .ok();
                    })
            })
        };
        let auto_space = {
            let weak = weak.clone();
            cx.new(move |cx| {
                ChoiceRadioGroup::new(cx, AutoSpaceMode::all().map(|mode| mode.label()))
                    .selected(auto_space_index)
                    .on_change(move |index, cx| {
                        let Some(mode) = AutoSpaceMode::all().get(index).copied() else {
                            return;
                        };
                        let window = cx.active_window();
                        let weak = weak.clone();
                        cx.defer(move |cx| {
                            let Some(window) = window else {
                                return;
                            };
                            let _ = window.update(cx, |_, window, cx| {
                                weak.update(cx, |this, cx| this.set_auto_space(mode, window, cx))
                                    .ok();
                            });
                        });
                    })
            })
        };

        Self {
            order,
            hint,
            auto_space,
            synced: Cell::new(Some((
                config.ui.order_mode,
                config.ui.hint_mode,
                config.ui.auto_space,
            ))),
        }
    }

    pub(crate) fn sync(&self, ui: &UiConfig, cx: &mut App) {
        let current = (ui.order_mode, ui.hint_mode, ui.auto_space);
        if self.synced.get() == Some(current) {
            return;
        }
        self.synced.set(Some(current));
        let order = option_index(&OrderMode::all(), &ui.order_mode, 0);
        let hint = option_index(&HintMode::all(), &ui.hint_mode, 0);
        let auto_space = option_index(&AutoSpaceMode::all(), &ui.auto_space, 0);

        self.order
            .update(cx, |group, cx| group.set_selected(order, cx));
        self.hint
            .update(cx, |group, cx| group.set_selected(hint, cx));
        self.auto_space
            .update(cx, |group, cx| group.set_selected(auto_space, cx));
    }
}

/// 设置页的表单与挂起状态。
pub struct SettingsPanel {
    pub config_field: TextField,
    pub articles_field: TextField,
    pub explain_cache_field: TextField,
    pub dict_field: TextField,
    pub font_select: Entity<GradientSelect>,
    /// 「文章字词」：正常顺序 / 简单乱序 / 分词乱序。
    pub order_select: Entity<GradientSelect>,
    /// 「高亮字词」：最短匹配 / 最长匹配。
    pub hint_select: Entity<GradientSelect>,
    /// 「当前字词显示」：高亮 / 下划线。
    pub current_word_select: Entity<GradientSelect>,
    /// 「自动空格」：关闭 / 总是开启 / 仅分词乱序时开启。
    pub auto_space_select: Entity<GradientSelect>,
    /// 「录入区高度」：默认 / 自定义。
    pub input_height_select: Entity<GradientSelect>,
    /// 「设置 → 提示词」里的默认提示词，落盘；文章页的提示词框是它的临时副本。
    pub prompt: AreaField,
    pub pending_ai: Option<PendingAi>,
    /// 「新增配置」那一行的校验 / 测试失败信息：只显示在 AI 配置区，不写全局状态栏。
    pub pending_ai_error: Option<SharedString>,
    /// 正在做接口测试的那一行会话号；`None` 表示空闲。
    pub testing_ai: Option<u64>,
    /// 「新增配置」的会话号发号器：测试结果只落到发起测试的那一行。
    ai_session_seq: u64,
    pub open_config: Entity<GradientButton>,
    pub copy_config: Entity<GradientButton>,
    pub open_articles: Entity<GradientButton>,
    pub copy_articles: Entity<GradientButton>,
    pub open_explain_cache: Entity<GradientButton>,
    /// 清空释义缓存；按钮名叫「清空」，按下先弹确认框。
    pub clear_explain_cache: Entity<GradientButton>,
    pub browse_dict: Entity<GradientButton>,
    /// 「自动探测」：清掉手动选的路径，按小狼毫的设定重找一张码表。
    pub auto_dict: Entity<GradientButton>,
    pub reload_dict: Entity<GradientButton>,
}

impl SettingsPanel {
    /// 新开一行待添加配置时发一个会话号：测试回调只认这个号。
    pub fn next_ai_session(&mut self) -> u64 {
        self.ai_session_seq += 1;
        self.ai_session_seq
    }

    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<AppView>,
        paths: &Paths,
        config: &Config,
        weak: WeakEntity<AppView>,
    ) -> Self {
        let config_field = TextField::disabled(
            window,
            cx,
            crate::config::native_path(&paths.config),
            "配置文件路径",
        );
        let articles_field = TextField::disabled(
            window,
            cx,
            crate::config::native_path(&paths.articles),
            "文章目录",
        );
        let explain_cache_field = TextField::disabled(
            window,
            cx,
            crate::config::native_path(&paths.explain_cache),
            "释义缓存目录",
        );
        let dict_field = TextField::readonly(
            window,
            cx,
            config.dict_path.clone(),
            "Rime 码表 (*.dict.yaml / *.schema.yaml / *.zip / *.txt)",
        );
        let open_config = {
            let path = paths.config.clone();
            sk_button(cx, weak.clone(), "打开", move |this, _window, cx| {
                this.open_path(path.clone(), cx)
            })
        };
        let copy_config = {
            let path = crate::config::native_path(&paths.config);
            sk_button(cx, weak.clone(), "复制", move |this, _window, cx| {
                this.copy_text(path.clone(), "配置文件路径", cx)
            })
        };
        let open_articles = {
            let path = paths.articles.clone();
            sk_button(cx, weak.clone(), "打开", move |this, _window, cx| {
                this.open_path(path.clone(), cx)
            })
        };
        let copy_articles = {
            let path = crate::config::native_path(&paths.articles);
            sk_button(cx, weak.clone(), "复制", move |this, _window, cx| {
                this.copy_text(path.clone(), "文章目录", cx)
            })
        };
        let open_explain_cache = {
            let path = paths.explain_cache.clone();
            sk_button(cx, weak.clone(), "打开", move |this, _window, cx| {
                this.open_path(path.clone(), cx)
            })
        };
        let clear_explain_cache = sk_button(cx, weak.clone(), "清空", |this, _window, cx| {
            this.confirm_clear_explain_cache(cx)
        });
        let browse_dict = sk_button(cx, weak.clone(), "浏览", |this, window, cx| {
            this.browse_dict(window, cx)
        });
        let auto_dict = sk_button(cx, weak.clone(), "自动探测", |this, window, cx| {
            this.detect_dict(window, cx)
        });
        let reload_dict = sk_button(cx, weak.clone(), "刷新", |this, window, cx| {
            this.load_dict(window, cx)
        });
        let font_select = enum_select(
            cx,
            weak.clone(),
            SETTINGS_SELECT_WIDTH,
            FontTier::all().to_vec(),
            FontTier::all().iter().map(|tier| tier.label()).collect(),
            option_index(&FontTier::all(), &config.ui.font_tier, 1),
            |this, tier, _window, cx| this.set_font_tier(tier, cx),
        );
        let order_select = enum_select(
            cx,
            weak.clone(),
            SETTINGS_SELECT_WIDTH,
            OrderMode::all().to_vec(),
            OrderMode::all().iter().map(|mode| mode.label()).collect(),
            option_index(&OrderMode::all(), &config.ui.order_mode, 0),
            |this, mode, window, cx| this.set_order_mode(mode, window, cx),
        );
        let hint_select = enum_select(
            cx,
            weak.clone(),
            SETTINGS_SELECT_WIDTH,
            HintMode::all().to_vec(),
            HintMode::all().iter().map(|mode| mode.label()).collect(),
            option_index(&HintMode::all(), &config.ui.hint_mode, 0),
            |this, mode, _window, cx| this.set_hint_mode(mode, cx),
        );
        let current_word_select = enum_select(
            cx,
            weak.clone(),
            SETTINGS_SELECT_WIDTH,
            CurrentWordStyle::all().to_vec(),
            CurrentWordStyle::all()
                .iter()
                .map(|style| style.label())
                .collect(),
            option_index(&CurrentWordStyle::all(), &config.ui.current_word, 0),
            |this, style, _window, cx| this.set_current_word_style(style, cx),
        );
        let auto_space_select = enum_select(
            cx,
            weak.clone(),
            SETTINGS_SELECT_WIDTH,
            AutoSpaceMode::all().to_vec(),
            AutoSpaceMode::all()
                .iter()
                .map(|mode| mode.label())
                .collect(),
            option_index(&AutoSpaceMode::all(), &config.ui.auto_space, 0),
            |this, mode, window, cx| this.set_auto_space(mode, window, cx),
        );
        let prompt = AreaField::new(
            window,
            cx,
            config.ui.default_prompt.clone(),
            "可用 {{主题}} 这样的占位符",
            6,
        );
        let input_height_select = enum_select(
            cx,
            weak.clone(),
            SETTINGS_SELECT_WIDTH,
            InputHeightMode::all().to_vec(),
            InputHeightMode::all()
                .iter()
                .map(|mode| mode.label())
                .collect(),
            option_index(&InputHeightMode::all(), &config.ui.input_height_mode, 0),
            |this, mode, _window, cx| this.set_input_height_mode(mode, cx),
        );
        Self {
            config_field,
            articles_field,
            explain_cache_field,
            dict_field,
            font_select,
            order_select,
            hint_select,
            current_word_select,
            auto_space_select,
            input_height_select,
            prompt,
            pending_ai: None,
            pending_ai_error: None,
            testing_ai: None,
            ai_session_seq: 0,
            open_config,
            copy_config,
            open_articles,
            copy_articles,
            open_explain_cache,
            clear_explain_cache,
            browse_dict,
            auto_dict,
            reload_dict,
        }
    }
}

/// 码表生成面板。
pub struct DictPanel {
    pub code_len: TextField,
    pub rows: Vec<AnalysisRow>,
    pub analyser_len: Option<usize>,
    pub error: Option<String>,
}

impl DictPanel {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<AppView>) -> Self {
        let code_len = TextField::new(window, cx, "", "码长，例如 4", false);
        Self {
            code_len,
            rows: Vec::new(),
            analyser_len: None,
            error: None,
        }
    }
}

/// 一枚样式库的渐变描边按钮：统一 Medium 尺寸，点击转发给视图方法。
pub(crate) fn sk_button(
    cx: &mut Context<AppView>,
    weak: WeakEntity<AppView>,
    label: &'static str,
    action: impl Fn(&mut AppView, &mut Window, &mut Context<AppView>) + 'static,
) -> Entity<GradientButton> {
    cx.new(move |_| {
        GradientButton::new()
            .label(label)
            .on_click(move |_, window, cx| {
                weak.update(cx, |this, cx| action(this, window, cx)).ok();
            })
    })
}

#[cfg(test)]
mod tests {
    // 不用 `use super::*`：父模块 glob 进来的 `gpui_kit::*` 里也有 `test` 宏，
    // 会把 `#[test]` 抢过去并展开到递归上限。
    use super::{MEMORY_CACHE_MAX, OnlinePanel};
    use crate::online::Entry;

    /// 内存缓存只留固定条数：超了按插入顺序淘汰，不能让长会话一直涨。
    #[test]
    fn memory_cache_is_capped_and_evicts_the_oldest() {
        let dir =
            std::env::temp_dir().join(format!("intelligent-typer-2-panels-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut panel = OnlinePanel::new(dir.clone());
        for index in 0..(MEMORY_CACHE_MAX + 5) {
            panel.remember(&format!("词{index}"), Entry::default());
        }
        assert_eq!(panel.cache.len(), MEMORY_CACHE_MAX);
        assert!(!panel.cache.contains_key("词0"), "最旧的被淘汰");
        assert!(
            panel
                .cache
                .contains_key(&format!("词{}", MEMORY_CACHE_MAX + 4)),
            "最新的留下"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
