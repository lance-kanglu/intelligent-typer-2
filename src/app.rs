//! 应用状态与顶层渲染：顶栏、状态栏、三页切换与跨页面共享的数据。
//!
//! 页面各自的排版在 [`crate::pages`] 下；这里只留跨域的核心：窗口、配置、文章库、
//! 码表、当前会话、面板开关、主题与背景任务管道。

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::input::{AnyInputState, EditorState, InputEvent, TextareaState};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::table::TableState;
use gpui_kit::component::{ThemeMode, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_kit_skeuomorph::{
    ChoiceCheckbox, ChoiceRadioGroup, DoubleBorderInput, GradientButton, GradientSegmented,
    GradientSelect, ThemeProgress,
};

use crate::article::scramble::{Rng, scramble};
use crate::article::{
    Article, ArticleRepo, ArticleSource, OrderMode, PendingImport, UNFAMILIAR_TITLE,
};
use crate::config::{
    AiCacheKey, AiProvider, AutoSpaceMode, Config, DictPathState, FontTier, InputHeightMode, Paths,
    UiConfig,
};
use crate::icon_toggle::IconToggle;
use crate::pages::{Page, SectionScroll};
use crate::platform::{self, KeyListener, TitlebarAppearance};
use crate::rime::{DictStatus, RimeDict};
use crate::theme::{self, Palette};
use crate::typing::{HintMode, Session, classify};
use crate::ui::layout;
use crate::ui::widgets::{AreaField, TextField};

use crate::pages::articles::{AnalysisRow, AnalysisTable, ArticlesTable, articles_page};
use crate::pages::settings::{AiConfigTable, PendingAi, settings_page};
use crate::pages::typing::typing_page;

/// 截图核对用的环境变量：启动时覆盖字号档位、把页面滚到某一节。
pub const FONT_ENV: &str = "ITYPER2_FONT";
pub const SECTION_ENV: &str = "ITYPER2_SECTION";

/// 一次保存文章时，标题已经存在时的确认动作。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ConfirmAction {
    OverwriteArticle,
    ClearArticleEditor,
    /// 导入超长文件：确认只保留前 [`crate::article::IMPORT_CHAR_CAP`] 个字。
    TruncatedImport,
}

/// 一批正在导入的文件：普通文件直接落盘，超长的逐个等用户确认。
#[derive(Default)]
struct ImportBatch {
    queue: VecDeque<PendingImport>,
    /// 正在等用户确认截断的那一篇。
    pending: Option<PendingImport>,
    imported: usize,
    /// 确认按上限保留的篇数。
    truncated: usize,
    /// 用户点了「取消」的篇数。
    cancelled: usize,
    /// 扩展名不认识、没去读的文件数。
    skipped: usize,
    failed: usize,
    errors: Vec<String>,
    last_id: Option<String>,
}

/// 自绘的模态对话框：重命名与两类确认。
pub enum DialogState {
    RenameArticle {
        id: String,
        input: TextField,
    },
    RenameProvider {
        old_name: String,
        input: TextField,
    },
    Confirm {
        title: SharedString,
        message: SharedString,
        action: ConfirmAction,
    },
}

/// 打字页的录入框与自动滚动状态。
pub struct TypingView {
    pub capture: Entity<EditorState>,
    pub capture_focus: FocusHandle,
    pub article_scroll: ScrollHandle,
    pub(crate) row_text: String,
    pub(crate) row_font: f32,
    pub(crate) row_width: f32,
    pub(crate) row_table: layout::RowTable,
    pub(crate) scroll_key: Option<ScrollKey>,
    pub overscroll_rows: usize,
    pub pos_since: Instant,
    pub last_unit: String,
    /// 这一轮是否已经有过输入：第一个字的时间从真正开始打字算，而不是从载入文章算。
    pub typed_any: bool,
    pub noted_errors: HashSet<String>,
    pub pending_unfamiliar: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ScrollKey {
    pub(crate) pos: usize,
    pub(crate) unit_len: usize,
    pub(crate) font_size: f32,
    pub(crate) viewport_h: f32,
    pub(crate) wrap_width: f32,
}

impl TypingView {
    fn new(window: &mut Window, cx: &mut Context<AppView>) -> Self {
        let capture = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("plaintext")
                .line_number(false)
                .folding(false)
                .auto_close(false)
                .smart_indent(false)
                .searchable(false)
                // 打字区不弹右键菜单：这是一块只用来跟打的纸，剪切 / 粘贴在这里没有意义。
                .context_menu(false)
                // 只要出现第二行就开超量滚动；行数按视口高在渲染时折算。
                .scroll_beyond_last_line(Some(1))
        });
        let capture_focus = AnyInputState::from(capture.clone()).focus_handle(cx);
        Self {
            capture,
            capture_focus,
            article_scroll: ScrollHandle::new(),
            row_text: String::new(),
            row_font: 0.0,
            row_width: 0.0,
            row_table: layout::RowTable::default(),
            scroll_key: None,
            overscroll_rows: 1,
            pos_since: Instant::now(),
            last_unit: String::new(),
            typed_any: false,
            noted_errors: HashSet::new(),
            pending_unfamiliar: Vec::new(),
        }
    }

    pub fn reset_measure(&mut self) {
        self.scroll_key = None;
        self.pos_since = Instant::now();
        self.last_unit.clear();
        self.typed_any = false;
        self.noted_errors.clear();
        self.pending_unfamiliar.clear();
        self.article_scroll.set_offset(point(px(0.), px(0.)));
    }
}

/// 文章编辑器的统计快照：正文没变就不重算。
#[derive(Clone, Copy, Default)]
pub struct EditorStats {
    pub chars: usize,
    pub words: usize,
    pub paragraphs: usize,
    /// 一级字表 / 二级字表 / 其他字符的百分比。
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
    fn new(window: &mut Window, cx: &mut Context<AppView>) -> Self {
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
    /// 模型列表的失败信息：只在 AI 面板里显示，不写全局状态栏。
    pub model_error: Option<SharedString>,
    /// 「刷新模型」：只拉当前配置，不看缓存。
    pub refresh_button: Entity<GradientButton>,
    pub coverage: Entity<GradientSelect>,
    pub effort: Entity<GradientSelect>,
    pub topic: TextField,
    pub prompt: AreaField,
    pub tokenize_button: Entity<GradientButton>,
    pub generating: bool,
}

/// 「分词上限」的默认值：目标字词最多保留多少个词。
pub const DEFAULT_TOKENIZE_LIMIT: usize = 200;

impl AiPanel {
    fn new(
        window: &mut Window,
        cx: &mut Context<AppView>,
        config: &Config,
        weak: WeakEntity<AppView>,
    ) -> Self {
        let provider_names: Vec<String> = config.ai.iter().map(|p| p.name.clone()).collect();
        let selected = provider_names
            .iter()
            .position(|name| name == &config.ui.ai_provider)
            .unwrap_or(0);
        let names_for_select = provider_names.clone();
        let provider = {
            let weak = weak.clone();
            cx.new(move |_| {
                GradientSelect::new(px(220.), names_for_select.iter().map(|s| s.as_str()))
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
                GradientSelect::new(px(220.), Vec::<String>::new())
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
                    .label("刷新模型")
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
                px(160.),
                crate::config::CoverageMode::all().map(|m| m.label()),
            )
            .selected(1)
        });
        let effort = cx.new(|_| {
            GradientSelect::new(
                px(160.),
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
            model_error: None,
            refresh_button,
            coverage,
            effort,
            topic,
            prompt,
            tokenize_button,
            generating: false,
        }
    }
}

/// 打字页「快捷设置」的五组单选。
pub struct QuickSettings {
    pub font: Entity<ChoiceRadioGroup>,
    pub order: Entity<ChoiceRadioGroup>,
    pub hint: Entity<ChoiceRadioGroup>,
    pub auto_space: Entity<ChoiceRadioGroup>,
    pub input_height: Entity<ChoiceRadioGroup>,
}

impl QuickSettings {
    fn new(cx: &mut Context<AppView>, weak: WeakEntity<AppView>, config: &Config) -> Self {
        let font_index = FontTier::all()
            .iter()
            .position(|tier| *tier == config.ui.font_tier)
            .unwrap_or(1);
        let order_index = OrderMode::all()
            .iter()
            .position(|mode| *mode == config.ui.order_mode)
            .unwrap_or(0);
        let hint_index = HintMode::all()
            .iter()
            .position(|mode| *mode == config.ui.hint_mode)
            .unwrap_or(0);
        let auto_space_index = AutoSpaceMode::all()
            .iter()
            .position(|mode| *mode == config.ui.auto_space)
            .unwrap_or(0);
        let input_height_index = InputHeightMode::all()
            .iter()
            .position(|mode| *mode == config.ui.input_height_mode)
            .unwrap_or(0);

        let font = {
            let weak = weak.clone();
            cx.new(move |cx| {
                ChoiceRadioGroup::new(cx, FontTier::all().map(|tier| tier.label()))
                    .selected(font_index)
                    .on_change(move |index, cx| {
                        let Some(tier) = FontTier::all().get(index).copied() else {
                            return;
                        };
                        weak.update(cx, |this, cx| this.set_font_tier(tier, cx))
                            .ok();
                    })
            })
        };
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
        let input_height = {
            let weak = weak.clone();
            cx.new(move |cx| {
                ChoiceRadioGroup::new(cx, InputHeightMode::all().map(|mode| mode.label()))
                    .selected(input_height_index)
                    .on_change(move |index, cx| {
                        let Some(mode) = InputHeightMode::all().get(index).copied() else {
                            return;
                        };
                        weak.update(cx, |this, cx| this.set_input_height_mode(mode, cx))
                            .ok();
                    })
            })
        };

        Self {
            font,
            order,
            hint,
            auto_space,
            input_height,
        }
    }

    pub(crate) fn sync(&self, ui: &UiConfig, cx: &mut App) {
        let font = FontTier::all()
            .iter()
            .position(|tier| *tier == ui.font_tier)
            .unwrap_or(1);
        let order = OrderMode::all()
            .iter()
            .position(|mode| *mode == ui.order_mode)
            .unwrap_or(0);
        let hint = HintMode::all()
            .iter()
            .position(|mode| *mode == ui.hint_mode)
            .unwrap_or(0);
        let auto_space = AutoSpaceMode::all()
            .iter()
            .position(|mode| *mode == ui.auto_space)
            .unwrap_or(0);
        let input_height = InputHeightMode::all()
            .iter()
            .position(|mode| *mode == ui.input_height_mode)
            .unwrap_or(0);

        self.font
            .update(cx, |group, cx| group.set_selected(font, cx));
        self.order
            .update(cx, |group, cx| group.set_selected(order, cx));
        self.hint
            .update(cx, |group, cx| group.set_selected(hint, cx));
        self.auto_space
            .update(cx, |group, cx| group.set_selected(auto_space, cx));
        self.input_height
            .update(cx, |group, cx| group.set_selected(input_height, cx));
    }
}

/// 设置页的表单与挂起状态。
pub struct SettingsPanel {
    pub config_field: TextField,
    pub articles_field: TextField,
    pub dict_field: TextField,
    pub font_select: Entity<GradientSelect>,
    /// 「文章字词」：正常顺序 / 简单乱序 / 分词乱序。
    pub order_select: Entity<GradientSelect>,
    /// 「高亮字词」：最短匹配 / 最长匹配。
    pub hint_select: Entity<GradientSelect>,
    /// 「自动空格」：关闭 / 总是开启 / 仅分词乱序时开启。
    pub auto_space_select: Entity<GradientSelect>,
    /// 「录入区高度」：默认 / 自定义。
    pub input_height_select: Entity<GradientSelect>,
    /// 「设置 → 提示词」里的默认提示词，落盘；文章页的提示词框是它的临时副本。
    pub prompt: AreaField,
    pub pending_ai: Option<PendingAi>,
    /// 「新增配置」那一行的校验 / 测试失败信息：只显示在 AI 配置区，不写全局状态栏。
    pub pending_ai_error: Option<SharedString>,
    pub testing_ai: bool,
    pub open_config: Entity<GradientButton>,
    pub copy_config: Entity<GradientButton>,
    pub open_articles: Entity<GradientButton>,
    pub copy_articles: Entity<GradientButton>,
    pub browse_dict: Entity<GradientButton>,
    /// 「自动探测」：清掉手动选的路径，按小狼毫的设定重找一张码表。
    pub auto_dict: Entity<GradientButton>,
    pub reload_dict: Entity<GradientButton>,
}

impl SettingsPanel {
    fn new(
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
        let browse_dict = sk_button(cx, weak.clone(), "浏览", |this, _window, cx| {
            this.browse_dict(cx)
        });
        let auto_dict = sk_button(cx, weak.clone(), "自动探测", |this, window, cx| {
            this.detect_dict(window, cx)
        });
        let reload_dict = sk_button(cx, weak.clone(), "刷新", |this, window, cx| {
            this.load_dict(window, cx)
        });
        let initial_tier = config.ui.font_tier;
        let font_select = {
            let weak = weak.clone();
            cx.new(move |_| {
                GradientSelect::new(px(200.), FontTier::all().map(|tier| tier.label()))
                    .selected(
                        FontTier::all()
                            .iter()
                            .position(|tier| *tier == initial_tier)
                            .unwrap_or(1),
                    )
                    .on_select(move |index, _, cx| {
                        let Some(tier) = FontTier::all().get(index).copied() else {
                            return;
                        };
                        weak.update(cx, |this, cx| this.set_font_tier(tier, cx))
                            .ok();
                    })
            })
        };
        let initial_order = config.ui.order_mode;
        let order_select = {
            let weak = weak.clone();
            cx.new(move |_| {
                GradientSelect::new(px(200.), OrderMode::all().map(|mode| mode.label()))
                    .selected(
                        OrderMode::all()
                            .iter()
                            .position(|mode| *mode == initial_order)
                            .unwrap_or(0),
                    )
                    .on_select(move |index, window, cx| {
                        let Some(mode) = OrderMode::all().get(index).copied() else {
                            return;
                        };
                        weak.update(cx, |this, cx| this.set_order_mode(mode, window, cx))
                            .ok();
                    })
            })
        };
        let initial_hint = config.ui.hint_mode;
        let hint_select = {
            let weak = weak.clone();
            cx.new(move |_| {
                GradientSelect::new(px(200.), HintMode::all().map(|mode| mode.label()))
                    .selected(
                        HintMode::all()
                            .iter()
                            .position(|mode| *mode == initial_hint)
                            .unwrap_or(0),
                    )
                    .on_select(move |index, _, cx| {
                        let Some(mode) = HintMode::all().get(index).copied() else {
                            return;
                        };
                        weak.update(cx, |this, cx| this.set_hint_mode(mode, cx))
                            .ok();
                    })
            })
        };
        let initial_auto_space = config.ui.auto_space;
        let auto_space_select = {
            let weak = weak.clone();
            cx.new(move |_| {
                GradientSelect::new(px(200.), AutoSpaceMode::all().map(|mode| mode.label()))
                    .selected(
                        AutoSpaceMode::all()
                            .iter()
                            .position(|mode| *mode == initial_auto_space)
                            .unwrap_or(0),
                    )
                    .on_select(move |index, window, cx| {
                        let Some(mode) = AutoSpaceMode::all().get(index).copied() else {
                            return;
                        };
                        weak.update(cx, |this, cx| this.set_auto_space(mode, window, cx))
                            .ok();
                    })
            })
        };
        let prompt = AreaField::new(
            window,
            cx,
            config.ui.default_prompt.clone(),
            "可用 {{主题}} 这样的占位符",
            6,
        );
        let initial_input_height = config.ui.input_height_mode;
        let input_height_select = {
            let weak = weak.clone();
            cx.new(move |_| {
                GradientSelect::new(px(200.), InputHeightMode::all().map(|mode| mode.label()))
                    .selected(
                        InputHeightMode::all()
                            .iter()
                            .position(|mode| *mode == initial_input_height)
                            .unwrap_or(0),
                    )
                    .on_select(move |index, _window, cx| {
                        let Some(mode) = InputHeightMode::all().get(index).copied() else {
                            return;
                        };
                        weak.update(cx, |this, cx| this.set_input_height_mode(mode, cx))
                            .ok();
                    })
            })
        };
        Self {
            config_field,
            articles_field,
            dict_field,
            font_select,
            order_select,
            hint_select,
            auto_space_select,
            input_height_select,
            prompt,
            pending_ai: None,
            pending_ai_error: None,
            testing_ai: false,
            open_config,
            copy_config,
            open_articles,
            copy_articles,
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
    fn new(window: &mut Window, cx: &mut Context<AppView>) -> Self {
        let code_len = TextField::new(window, cx, "", "码长，例如 4", false);
        Self {
            code_len,
            rows: Vec::new(),
            analyser_len: None,
            error: None,
        }
    }
}

/// 应用根视图。
pub struct AppView {
    pub paths: Paths,
    pub config: Config,
    pub repo: ArticleRepo,
    /// 文章列表表格：行快照在文章库版本变化时同步。
    pub article_table: Entity<TableState<ArticlesTable>>,
    /// AI 配置表格。
    pub ai_table: Entity<TableState<AiConfigTable>>,
    /// 码长分析结果表格。
    pub analysis_table: Entity<TableState<AnalysisTable>>,
    pub dict: Option<Arc<RimeDict>>,
    pub dict_status: DictStatus,
    /// 码表加载时算好的「各码长词条数」：文章页每帧只读这一份，不再全表扫描。
    pub dict_buckets: Option<[usize; 10]>,
    /// 码表加载的请求序号：连续换表时只认最后一次的结果。
    dict_token: u64,
    pub palette: Palette,
    /// 当前深浅色：启动时取系统外观，之后跟随系统变化，除非用户在顶栏手动选过。
    pub mode: ThemeMode,
    /// 系统主题色 (0xRRGGBB)；取不到时为 `None`，沿用组件默认 primary。
    pub primary: Option<u32>,
    /// 用户在顶栏手动选过深浅色：运行中不再跟随系统。
    mode_override: bool,
    pub page: Page,
    /// 上次渲染所处的窄窗口档位 (左栏, 右栏 是否应自动收起)；跨档位时清掉手动拉开。
    panel_band: Option<(bool, bool)>,
    /// 用户在窄窗口里手动拉开过左 / 右栏：本档位内不自动收起。
    manual_left: bool,
    manual_right: bool,
    /// 顶栏「快捷设置」面板是否展开：这个按钮只在打字页出现。
    pub quick_settings_open: bool,
    pub status: SharedString,
    pub status_error: bool,
    /// 最近一次配置写盘失败的信息：状态栏优先显示它，直到下一次保存成功。
    pub save_error: Option<SharedString>,
    pub now: Instant,
    titlebar: TitlebarAppearance,
    pub nav_switch: Entity<GradientSegmented>,
    pub theme_switch: Entity<GradientSegmented>,
    pub left_toggle: Entity<IconToggle>,
    pub right_toggle: Entity<IconToggle>,
    /// 右栏「进度」那根 6px 进度条 (gpui-kit-skeuomorph 的主题色进度条)。
    pub progress: Entity<ThemeProgress>,
    pub article_sections: SectionScroll,
    pub settings_sections: SectionScroll,
    /// 文章库里那一份原文：练习文本按「文章字词」从它派生 (见 [`Self::start_practice`])。
    pub base_article: Option<Article>,
    pub article: Option<Article>,
    pub session: Option<Session>,
    pub typing: TypingView,
    pub quick_settings: QuickSettings,
    pub editor: ArticleEditor,
    pub ai: AiPanel,
    pub dict_panel: DictPanel,
    pub settings: SettingsPanel,
    pub dialog: Option<DialogState>,
    /// 正在处理的一批导入文件；空闲时为 `None`。
    import_batch: Option<ImportBatch>,
    pub unfamiliar_view: Entity<TextareaState>,
    pub unfamiliar_field: Entity<DoubleBorderInput>,
    keys: KeyListener,
    pub quick_settings_button: Entity<GradientButton>,
    pub import_button: Entity<GradientButton>,
    pub restore_button: Entity<GradientButton>,
    pub undo_button: Entity<GradientButton>,
    /// 「撤销删除」的禁用版：没有可撤销的删除时顶上。
    pub undo_button_disabled: Entity<GradientButton>,
    pub save_button: Entity<GradientButton>,
    pub export_button: Entity<GradientButton>,
    pub fill_button: Entity<GradientButton>,
    pub clear_button: Entity<GradientButton>,
    pub generate_button: Entity<GradientButton>,
    pub generate_button_disabled: Entity<GradientButton>,
    pub analyze_button: Entity<GradientButton>,
    pub add_ai_button: Entity<GradientButton>,
    pub dialog_confirm: Entity<GradientButton>,
    pub dialog_confirm_disabled: Entity<GradientButton>,
    pub dialog_cancel: Entity<GradientButton>,
    dialog_sub: Option<Subscription>,
    _tasks: Vec<Task<()>>,
    _subs: Vec<Subscription>,
}

impl AppView {
    pub fn new(
        mode: ThemeMode,
        primary: Option<u32>,
        forced: bool,
        palette: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let paths = Paths::resolve().unwrap_or_else(|_| {
            let root = PathBuf::from(".");
            Paths {
                articles: root.join("articles"),
                config: root.join("config.json"),
                seed: root.join("seed"),
                schemas: root.join("schemas"),
                root,
            }
        });
        let (mut config, config_warning) = Config::load(&paths);
        // 截图核对用：只覆盖内存里的配置，不落盘。
        if let Ok(tier) = std::env::var(FONT_ENV)
            && let Some(tier) = crate::config::FontTier::from_label(tier.trim())
        {
            config.ui.font_tier = tier;
        }
        // 码表路径不在这里预解析：`load_dict` 会区分「从没配置」与「配置了但文件不在」，
        // 后者必须报错，不能把猜到的路径写回配置。
        let initial_section = std::env::var(SECTION_ENV)
            .ok()
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(0);
        let repo = ArticleRepo::load(&paths);
        let weak = cx.entity().downgrade();
        let page = Page::from_env().unwrap_or(Page::Typing);

        let article_table = {
            let weak = weak.clone();
            cx.new(|cx| {
                TableState::new(ArticlesTable::new(weak), window, cx)
                    .row_selectable(true)
                    .col_selectable(false)
                    .sortable(true)
                    .col_resizable(true)
                    .col_movable(false)
            })
        };
        let ai_table = {
            let weak = weak.clone();
            cx.new(|cx| {
                TableState::new(AiConfigTable::new(weak), window, cx)
                    .row_selectable(true)
                    .col_selectable(false)
                    .col_resizable(true)
                    .col_movable(false)
            })
        };
        let analysis_table = {
            let weak = weak.clone();
            cx.new(|cx| {
                TableState::new(AnalysisTable::new(weak), window, cx)
                    .row_selectable(true)
                    .col_selectable(false)
                    .col_resizable(true)
                    .col_movable(false)
            })
        };

        let nav_switch = {
            let weak = weak.clone();
            cx.new(|cx| {
                GradientSegmented::new(cx, Page::ALL)
                    .selected(page.index())
                    .on_select(move |index, window, cx| {
                        weak.update(cx, |this, cx| {
                            this.set_page(Page::from_index(index), window, cx)
                        })
                        .ok();
                    })
            })
        };
        let theme_switch = {
            let weak = weak.clone();
            let selected = theme::mode_index(mode);
            cx.new(|cx| {
                GradientSegmented::new(cx, ["浅色", "深色"])
                    .selected(selected)
                    .on_select(move |index, window, cx| {
                        weak.update(cx, |this, cx| this.select_mode(index, window, cx))
                            .ok();
                    })
            })
        };
        let left_toggle = {
            let weak = weak.clone();
            let hidden = !config.ui.show_left_panel;
            cx.new(|cx| {
                let mut toggle = IconToggle::left(hidden, move |hidden, window, cx| {
                    weak.update(cx, |this, cx| {
                        this.config.ui.show_left_panel = !hidden;
                        // 窄窗口里手动拉开：本档位内不再自动收起这一栏。
                        this.manual_left = !hidden && this.left_auto_hidden(window);
                        this.save_config(cx);
                        this.set_status(
                            if hidden {
                                "已隐藏左栏"
                            } else {
                                "已显示左栏"
                            },
                            cx,
                        );
                        cx.notify();
                    })
                    .ok();
                    true
                });
                toggle.set_disabled(!page.has_nav() && page != Page::Typing, cx);
                toggle
            })
        };
        let right_toggle = {
            let weak = weak.clone();
            let hidden = !config.ui.show_right_panel;
            cx.new(|cx| {
                let mut toggle = IconToggle::right(hidden, move |hidden, window, cx| {
                    weak.update(cx, |this, cx| {
                        this.config.ui.show_right_panel = !hidden;
                        this.manual_right = !hidden && this.right_auto_hidden(window);
                        this.save_config(cx);
                        this.set_status(
                            if hidden {
                                "已隐藏右栏"
                            } else {
                                "已显示右栏"
                            },
                            cx,
                        );
                        cx.notify();
                    })
                    .ok();
                    true
                });
                toggle.set_disabled(!page.has_right_panel(), cx);
                toggle
            })
        };

        let quick_settings_button = {
            let weak = weak.clone();
            cx.new(|_| {
                GradientButton::new()
                    .label("快捷设置")
                    .on_click(move |_, _, cx| {
                        weak.update(cx, |this, cx| this.toggle_quick_settings(cx))
                            .ok();
                    })
            })
        };

        let import_button = page_button(cx, "导入文章", weak.clone());
        let restore_button = page_button(cx, "恢复内置", weak.clone());
        let undo_button = page_button(cx, "撤销删除", weak.clone());
        let undo_button_disabled =
            cx.new(|_| GradientButton::new().label("撤销删除").disabled(true));
        let save_button = {
            let weak = weak.clone();
            cx.new(|_| {
                GradientButton::new()
                    .primary()
                    .label("保存")
                    .on_click(move |_, window, cx| {
                        weak.update(cx, |this, cx| this.save_editor(window, cx))
                            .ok();
                    })
            })
        };
        let export_button = page_button(cx, "导出", weak.clone());
        let fill_button = page_button(cx, "填充到目标字词", weak.clone());
        let clear_button = page_button(cx, "清空", weak.clone());
        let generate_button = {
            let weak = weak.clone();
            cx.new(|_| {
                GradientButton::new()
                    .primary()
                    .label("生成")
                    .on_click(move |_, _, cx| {
                        weak.update(cx, |this, cx| this.generate_article(cx)).ok();
                    })
            })
        };
        let generate_button_disabled =
            cx.new(|_| GradientButton::new().primary().label("生成").disabled(true));
        let analyze_button = {
            let weak = weak.clone();
            cx.new(|_| {
                GradientButton::new()
                    .label("分析")
                    .on_click(move |_, window, cx| {
                        weak.update(cx, |this, cx| this.analyze_dict(window, cx))
                            .ok();
                    })
            })
        };
        let add_ai_button = {
            let weak = weak.clone();
            cx.new(|_| {
                GradientButton::new()
                    .label("新增配置")
                    .on_click(move |_, window, cx| {
                        weak.update(cx, |this, cx| this.begin_add_ai(window, cx))
                            .ok();
                    })
            })
        };

        let dialog_cancel = sk_button(cx, weak.clone(), "取消", |this, window, cx| {
            this.close_dialog(window, cx)
        });
        let dialog_confirm_disabled =
            cx.new(|_| GradientButton::new().primary().label("确定").disabled(true));
        let dialog_confirm = {
            let weak = weak.clone();
            cx.new(|_| {
                GradientButton::new()
                    .primary()
                    .label("确定")
                    .on_click(move |_, window, cx| {
                        weak.update(cx, |this, cx| {
                            if this.confirm_enabled(cx) {
                                this.confirm_dialog(window, cx);
                            }
                        })
                        .ok();
                    })
            })
        };
        let typing = TypingView::new(window, cx);
        let quick_settings = QuickSettings::new(cx, weak.clone(), &config);
        let editor = ArticleEditor::new(window, cx);
        let ai = AiPanel::new(window, cx, &config, weak.clone());
        let dict_panel = DictPanel::new(window, cx);
        let settings = SettingsPanel::new(window, cx, &paths, &config, weak.clone());
        let unfamiliar_view = cx.new(|cx| TextareaState::new(window, cx));
        let unfamiliar_field = cx.new(|cx| {
            DoubleBorderInput::new(unfamiliar_view.clone(), window, cx)
                .readonly(true)
                .fill_height()
        });
        let progress = cx.new(|_| ThemeProgress::new());

        let last_article = config.last_article.clone();
        let mut this = Self {
            paths,
            config,
            repo,
            article_table,
            ai_table,
            analysis_table,
            dict: None,
            dict_status: DictStatus::None,
            dict_buckets: None,
            dict_token: 0,
            palette,
            mode,
            primary,
            mode_override: forced,
            page,
            panel_band: None,
            manual_left: false,
            manual_right: false,
            quick_settings_open: false,
            status: SharedString::from("就绪"),
            status_error: false,
            save_error: None,
            now: Instant::now(),
            titlebar: TitlebarAppearance::default(),
            nav_switch,
            theme_switch,
            left_toggle,
            right_toggle,
            progress,
            article_sections: SectionScroll {
                selected: initial_section,
                ..SectionScroll::default()
            },
            settings_sections: SectionScroll {
                selected: initial_section,
                ..SectionScroll::default()
            },
            base_article: None,
            article: None,
            session: None,
            typing,
            quick_settings,
            editor,
            ai,
            dict_panel,
            settings,
            dialog: None,
            import_batch: None,
            unfamiliar_view,
            unfamiliar_field,
            keys: KeyListener::new(),
            quick_settings_button,
            import_button,
            restore_button,
            undo_button,
            undo_button_disabled,
            save_button,
            export_button,
            fill_button,
            clear_button,
            generate_button,
            generate_button_disabled,
            analyze_button,
            add_ai_button,
            dialog_confirm,
            dialog_confirm_disabled,
            dialog_cancel,
            dialog_sub: None,
            _tasks: Vec::new(),
            _subs: Vec::new(),
        };

        // 录入框：内容变化同步给引擎；焦点变化重算计时。
        let capture = this.typing.capture.clone();
        let capture_sub = cx.subscribe_in(
            &capture,
            window,
            |this: &mut Self, state, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.on_capture_changed(state, window, cx);
                }
            },
        );
        let focus = this.typing.capture_focus.clone();
        let focus_sub = cx.on_focus(&focus, window, |this, window, cx| {
            this.refresh_activity(window, cx)
        });
        let blur_sub = cx.on_blur(&focus, window, |this, window, cx| {
            this.refresh_activity(window, cx)
        });
        let activation_sub = cx.observe_window_activation(window, |this, window, cx| {
            this.refresh_activity(window, cx)
        });
        // 系统深浅色变化：用户没手动选过就跟着换。
        let appearance_weak = weak.clone();
        let appearance_sub = window.observe_window_appearance(move |window, cx| {
            let appearance = window.appearance();
            appearance_weak
                .update(cx, |this, cx| this.on_system_appearance(appearance, cx))
                .ok();
        });
        let editor_content = this.editor.content.state.clone();
        let editor_sub = cx.subscribe(
            &editor_content,
            |this: &mut Self, _state, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.editor.refresh_stats(cx);
                    cx.notify();
                }
            },
        );
        this._subs.extend([
            capture_sub,
            focus_sub,
            blur_sub,
            activation_sub,
            appearance_sub,
            editor_sub,
        ]);

        // 录入框里的 Tab 一律丢掉：编辑器自带一条 `tab → IndentInline` 的键绑定
        // (软制表符，默认插两个空格)，键绑定比元素上的键监听先分发，所以只能拦在
        // 「按键拦截器」这一层 —— 它跑在键绑定之前，停止传播之后绑定拿不到这一下，
        // 平台按键处理也按「已处理」回给系统，不会再补一个字符输入。
        let capture_focus = this.typing.capture_focus.clone();
        let tab_sub = cx.intercept_keystrokes(move |event, window, cx| {
            if event.keystroke.key == "tab" && capture_focus.is_focused(window) {
                cx.stop_propagation();
            }
        });
        this._subs.push(tab_sub);

        // 恢复上次打开的文章。
        if let Some(article) = this.repo.get(&last_article).cloned() {
            let id = article.id.clone();
            this.open_article(article, window, cx);
            this.config.last_article = id;
        } else if let Some(article) = this.repo.items().last().cloned() {
            let id = article.id.clone();
            this.open_article(article, window, cx);
            this.config.last_article = id;
        } else {
            this.status = SharedString::from("还没有文章：到「文章」页导入或生成一篇");
        }
        // 启动时的坏消息放在最后：前面「已载入《…》」之类的成功提示不能把它盖掉。
        let warning = startup_warning(config_warning, this.repo.corrupt());
        if let Some(warning) = warning {
            this.set_error(warning, cx);
        }

        let model_input = this.ai.model_input.state.clone();
        let model_sub = cx.subscribe(
            &model_input,
            |this: &mut Self, state, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) && this.ai.manual_model {
                    this.config.ui.ai_model = state.read(cx).value().to_string();
                    this.save_config(cx);
                }
            },
        );
        this._subs.push(model_sub);
        // 「设置 → 提示词」落盘；文章页那份只是临时覆盖，没被改过时才跟着更新。
        let settings_prompt = this.settings.prompt.state.clone();
        let settings_prompt_sub = cx.subscribe_in(
            &settings_prompt,
            window,
            |this: &mut Self, state, event, window, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let new_prompt = state.read(cx).value().to_string();
                let old_prompt = this.config.ui.default_prompt.clone();
                if new_prompt == old_prompt {
                    return;
                }
                if this.ai.prompt.text(cx) == old_prompt {
                    this.ai.prompt.set(new_prompt.clone(), window, cx);
                }
                this.config.ui.default_prompt = new_prompt;
                this.save_config(cx);
            },
        );
        this._subs.push(settings_prompt_sub);
        let closed_sub = cx.on_window_closed(|cx, _id| cx.quit());
        this._subs.push(closed_sub);
        this.refresh_unfamiliar_view(window, cx);
        this.start_ticker(cx);
        this.load_dict(window, cx);
        // 启动不联网：只把选中的配置名修成有效的，模型名单等切换配置或点「刷新模型」再拉。
        if !this.ai.provider_names.is_empty()
            && !this.ai.provider_names.contains(&this.config.ui.ai_provider)
        {
            this.config.ui.ai_provider = this.ai.provider_names[0].clone();
        }
        if initial_section > 0 {
            // 截图核对：等这一帧排完再滚，元素还没挂到树上时滚动会被丢掉。
            cx.defer_in(window, move |this, _window, cx| {
                this.article_sections
                    .handle
                    .scroll_to_top_of_item(initial_section);
                this.settings_sections
                    .handle
                    .scroll_to_top_of_item(initial_section);
                cx.notify();
            });
        }
        this
    }

    // ---------------------------------------------------------------- 基础

    pub fn set_status(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.status = message.into();
        self.status_error = false;
        cx.notify();
    }

    pub fn set_error(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        let message = message.into();
        // 状态栏会被下一次操作覆盖，日志不会：报障时至少还有这里可查。
        crate::applog::write(&format!("[错误] {message}"));
        self.status = message;
        self.status_error = true;
        cx.notify();
    }

    /// 保存配置。失败时把错误留在状态栏，直到下一次保存成功才撤下 ——
    /// 调用方紧接着的「已载入」之类成功提示不能把它盖掉。
    pub fn save_config(&mut self, cx: &mut Context<Self>) {
        match self.config.save(&self.paths) {
            Ok(()) => {
                if self.save_error.take().is_some() {
                    self.status = SharedString::from("配置已保存");
                    self.status_error = false;
                    cx.notify();
                }
            }
            Err(error) => {
                let message: SharedString = format!("保存配置失败：{error}").into();
                self.save_error = Some(message.clone());
                self.set_error(message, cx);
            }
        }
    }

    pub fn font_size(&self) -> f32 {
        self.config.ui.font_tier.px()
    }

    /// 当前的高亮字词粒度：提示信息、文章区高亮范围与常错字词都读这一个值。
    pub fn hint_mode(&self) -> HintMode {
        self.config.ui.hint_mode
    }

    pub fn mica(&self) -> bool {
        platform::mica_active()
    }

    /// 顶栏「快捷设置」按钮：展开 / 收起面板 (只在打字页可用)。
    pub fn toggle_quick_settings(&mut self, cx: &mut Context<Self>) {
        self.quick_settings_open = !self.quick_settings_open;
        cx.notify();
    }

    /// 收起「快捷设置」面板：点面板外面、按 Esc 或离开打字页时都走这里。
    pub fn close_quick_settings(&mut self, cx: &mut Context<Self>) {
        if self.quick_settings_open {
            self.quick_settings_open = false;
            cx.notify();
        }
    }

    /// 字号：设置页「打字」的下拉与快捷设置的单选框共用。
    pub fn set_font_tier(&mut self, tier: FontTier, cx: &mut Context<Self>) {
        if self.config.ui.font_tier == tier {
            return;
        }
        self.config.ui.font_tier = tier;
        self.save_config(cx);
        self.set_status(format!("字号已切到「{}」", tier.label()), cx);
    }

    pub fn set_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        // 「快捷设置」只在打字页出现，离开时把面板一起收起来。
        self.quick_settings_open = false;
        let left_disabled = !page.has_nav() && page != Page::Typing;
        self.left_toggle
            .update(cx, |toggle, cx| toggle.set_disabled(left_disabled, cx));
        self.right_toggle.update(cx, |toggle, cx| {
            toggle.set_disabled(!page.has_right_panel(), cx)
        });
        self.refresh_activity(window, cx);
        cx.notify();
    }

    // ---------------------------------------------------------------- 窄窗口收栏

    /// 当前页与窗口宽度下，左栏是否该自动收起。
    fn left_auto_hidden(&self, window: &Window) -> bool {
        layout::auto_collapse(self.page == Page::Typing, self.window_width(window)).0
    }

    /// 当前页与窗口宽度下，右栏是否该自动收起。
    fn right_auto_hidden(&self, window: &Window) -> bool {
        layout::auto_collapse(self.page == Page::Typing, self.window_width(window)).1
    }

    fn window_width(&self, window: &Window) -> f32 {
        window.viewport_size().width.as_f32()
    }

    /// 左栏最终是否显示：用户没有手动隐藏，且没被当前档位自动收起 (或在本档位手动拉开)。
    pub fn left_visible(&self, window: &Window) -> bool {
        self.config.ui.show_left_panel && (!self.left_auto_hidden(window) || self.manual_left)
    }

    /// 右栏最终是否显示，规则同 [`Self::left_visible`]。
    pub fn right_visible(&self, window: &Window) -> bool {
        self.config.ui.show_right_panel && (!self.right_auto_hidden(window) || self.manual_right)
    }

    /// 窗口跨过宽度档位 (或换页) 时清掉「手动拉开」：自动规则重新接管。
    ///
    /// 只清手动拉开、不动用户的显示 / 隐藏选择，所以拉宽后会恢复的恰好是
    /// 「被自动收起」的那一栏，用户自己收起来的栏不会被强行打开。
    fn sync_panel_band(&mut self, window: &Window) {
        let band = (
            self.left_auto_hidden(window),
            self.right_auto_hidden(window),
        );
        if self.panel_band != Some(band) {
            self.panel_band = Some(band);
            self.manual_left = false;
            self.manual_right = false;
        }
    }

    /// 顶栏手动选深浅色：只改运行期，不落盘；之后不再跟随系统。
    fn select_mode(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let mode = if index == 0 {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        self.mode_override = true;
        if self.mode != mode {
            self.mode = mode;
            self.palette = theme::apply_mode(mode, self.primary, cx);
        }
        self.titlebar.sync(window, mode.is_dark());
        cx.notify();
    }

    /// 系统深浅色变化：用户没手动选过就跟着换。
    fn on_system_appearance(&mut self, appearance: WindowAppearance, cx: &mut Context<Self>) {
        if self.mode_override {
            return;
        }
        let mode = ThemeMode::from(appearance);
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.palette = theme::apply_mode(mode, self.primary, cx);
        let index = theme::mode_index(mode);
        self.theme_switch
            .update(cx, |switch, cx| switch.set_selected(index, cx));
        cx.notify();
    }

    // ---------------------------------------------------------------- 后台任务

    pub(crate) fn run_background<T, F, H>(&mut self, cx: &mut Context<Self>, work: F, on_done: H)
    where
        T: Send + Sync + 'static,
        F: FnOnce() -> T + Send + 'static,
        H: FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    {
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .scheduler_executor()
                .spawn_dedicated(move |_exec| async move { work() })
                .await;
            this.update_in(cx, |this, window, cx| on_done(this, result, window, cx))
                .ok();
        });
        self._tasks.retain(|task| !task.is_ready());
        self._tasks.push(task);
    }

    fn start_ticker(&mut self, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let alive = this.update_in(cx, |this, window, cx| {
                    this.drain_key_presses(cx);
                    let running = this.session.as_ref().is_some_and(|s| s.is_counting());
                    if running {
                        this.now = Instant::now();
                        cx.notify();
                    }
                    if !this.typing.pending_unfamiliar.is_empty() {
                        let words = std::mem::take(&mut this.typing.pending_unfamiliar);
                        match this.repo.add_unfamiliar(&words) {
                            Ok(true) => {
                                this.refresh_unfamiliar_view(window, cx);
                                cx.notify();
                            }
                            Ok(false) => {}
                            Err(error) => {
                                this.set_error(format!("保存不熟字词失败：{error}"), cx);
                            }
                        }
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        self._tasks.retain(|task| !task.is_ready());
        self._tasks.push(task);
    }

    // ---------------------------------------------------------------- 码表

    pub fn load_dict(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = match self.config.dict_path_state() {
            DictPathState::Configured(path) => path,
            DictPathState::Unset => {
                // 从没配置过：继续自动探测小狼毫的设定，探测到的路径等加载成功再写回。
                let Some(path) = Config::guess_dict_path() else {
                    self.dict_status = DictStatus::None;
                    self.set_error("没有找到码表：到「设置 → 路径」选择一张 .dict.yaml", cx);
                    return;
                };
                path
            }
            DictPathState::Missing(path) => {
                // 配置过但文件不在：明确报错并保留原路径，绝不拿猜到的路径覆盖用户的选择。
                self.dict_status = DictStatus::Failed(format!("{} 不存在", path.display()));
                self.set_error(
                    format!(
                        "配置的码表不存在：{}。请重新「浏览」选择，或点「自动探测」按小狼毫的设定重找",
                        path.display()
                    ),
                    cx,
                );
                cx.notify();
                return;
            }
        };
        // 每次加载领一个递增序号：先发起的慢加载回来时序号已经过期，结果直接丢掉，
        // 免得它把后选的码表覆盖掉、还把旧路径写回配置。
        self.dict_token = self.dict_token.wrapping_add(1);
        let token = self.dict_token;
        self.dict_status = DictStatus::Loading(path.display().to_string());
        let loading = self.dict_status.label();
        self.set_status(loading, cx);
        let path_for_work = path.clone();
        let path_for_ui = path.clone();
        let schemas = self.paths.schemas.clone();
        self.run_background(
            cx,
            move || {
                // 方案文件与方案包都先落到一张码表；解析出来的这条路径才是配置该记的。
                let resolved = crate::rime::resolve_dict_source(&path_for_work, &schemas)
                    .map_err(|error| error.to_string())?;
                let dict = RimeDict::load(&resolved).map_err(|error| error.to_string())?;
                // 码长分布只在加载时算一次，跟码表一起带回界面线程。
                let buckets = crate::rime::analysis::code_len_buckets(&dict);
                Ok::<_, String>((resolved, Arc::new(dict), buckets))
            },
            move |this, result, window, cx| {
                // 过期请求连失败一起丢掉：用户已经在等后选的那一张表了。
                if this.dict_token != token {
                    return;
                }
                match result {
                    Ok((resolved, dict, buckets)) => {
                        this.config.dict_path = crate::config::native_path(&resolved);
                        this.save_config(cx);
                        this.dict_status = DictStatus::Ready(dict.stats());
                        this.dict_buckets = Some(buckets);
                        this.dict = Some(dict.clone());
                        if let Some(session) = this.session.as_mut() {
                            session.attach_dict(dict);
                        }
                        this.settings
                            .dict_field
                            .set(this.config.dict_path.clone(), window, cx);
                        crate::applog::write(&format!("码表已加载：{}", this.config.dict_path));
                        this.set_status(format!("码表已加载：{}", this.config.dict_path), cx);
                    }
                    Err(error) => {
                        this.dict_status = DictStatus::Failed(error.clone());
                        this.set_error(
                            format!("码表加载失败：{error} ({})", path_for_ui.display()),
                            cx,
                        );
                    }
                }
            },
        );
        // 输入框里显示的是最终那条路径。
        let value = self.config.dict_path.clone();
        self.settings.dict_field.set(value, window, cx);
    }

    /// 「自动探测」：清掉配置里的码表路径，按小狼毫的设定重新找一张。
    pub fn detect_dict(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.config.dict_path.clear();
        self.save_config(cx);
        self.load_dict(window, cx);
    }

    // ---------------------------------------------------------------- 文章与会话

    pub fn open_article(&mut self, article: Article, window: &mut Window, cx: &mut Context<Self>) {
        // 文章库里那一份始终原样留着：练习文本由「文章字词」从它派生。
        self.base_article = Some(article.clone());
        self.start_practice(&article, window, cx);
        self.config.last_article = article.id.clone();
        self.save_config(cx);
        self.set_status(format!("已载入《{}》", article.title), cx);
        cx.notify();
    }

    /// 按当前的「文章字词」与「自动空格」设置，从原文派生这一轮的练习文章与会话。
    ///
    /// 乱序每切一次就重新打乱一次 (派生出来的文本存在 [`Self::article`] 里，原文留在
    /// [`Self::base_article`])；「重来」([`Self::restart`]) 不走这里，它只重置会话，
    /// 所以同一轮练习里的顺序是稳定的。
    fn start_practice(&mut self, base: &Article, window: &mut Window, cx: &mut Context<Self>) {
        let order = self.config.ui.order_mode;
        let mut article = base.clone();
        article.content = scramble(&base.content, order, &mut Rng::from_clock());
        let mut session = Session::from_lines(&article.lines());
        if let Some(dict) = &self.dict {
            session.attach_dict(dict.clone());
        }
        session.set_auto_space(self.config.ui.auto_space.enabled(order));
        self.session = Some(session);
        self.article = Some(article);
        self.typing
            .capture
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.typing.reset_measure();
        let unit = self.current_unit();
        self.typing.last_unit = unit;
        self.refresh_activity(window, cx);
    }

    /// 当前待打单元的文字，按「高亮字词」的粒度取。
    pub fn current_unit(&self) -> String {
        self.session
            .as_ref()
            .and_then(|session| session.current_hint(self.hint_mode()))
            .map(|hint| hint.text)
            .unwrap_or_default()
    }

    /// 设置页「文章字词」：按新顺序重新派生练习文本，进度从头来。
    pub fn set_order_mode(&mut self, mode: OrderMode, window: &mut Window, cx: &mut Context<Self>) {
        if self.config.ui.order_mode == mode {
            return;
        }
        self.config.ui.order_mode = mode;
        self.save_config(cx);
        let Some(base) = self.base_article.clone() else {
            self.set_status(format!("已切到「{}」，载入文章后生效", mode.label()), cx);
            return;
        };
        self.start_practice(&base, window, cx);
        self.set_status(
            match mode {
                OrderMode::Normal => "已恢复原文顺序".to_string(),
                other => format!("已按「{}」重新打乱", other.label()),
            },
            cx,
        );
    }

    /// 设置页「高亮字词」：只换提示粒度与文章区高亮范围，不重排文章。
    pub fn set_hint_mode(&mut self, mode: HintMode, cx: &mut Context<Self>) {
        if self.config.ui.hint_mode == mode {
            return;
        }
        self.config.ui.hint_mode = mode;
        self.save_config(cx);
        let unit = self.current_unit();
        self.typing.last_unit = unit;
        self.set_status(format!("高亮字词已切到「{}」", mode.label()), cx);
    }

    /// 设置页「自动空格」：开关一变就按新规则重新同步一次录入框。
    ///
    /// 「仅分词乱序时开启」的实际开关跟着 [`Self::set_order_mode`] 走，两处算的是
    /// 同一个 [`AutoSpaceMode::enabled`]。
    pub fn set_auto_space(
        &mut self,
        mode: AutoSpaceMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.config.ui.auto_space == mode {
            return;
        }
        self.config.ui.auto_space = mode;
        self.save_config(cx);
        let on = mode.enabled(self.config.ui.order_mode);
        if let Some(session) = self.session.as_mut() {
            session.set_auto_space(on);
        }
        self.sync_capture(window, cx);
        self.set_status(format!("自动空格已切到「{}」", mode.label()), cx);
    }

    /// 设置页 / 快捷设置「录入区高度」：默认按窗口取固定比例，自定义用记住的高度。
    pub fn set_input_height_mode(&mut self, mode: InputHeightMode, cx: &mut Context<Self>) {
        if self.config.ui.input_height_mode == mode {
            return;
        }
        self.config.ui.input_height_mode = mode;
        self.save_config(cx);
        self.set_status(format!("录入区高度已切到「{}」", mode.label()), cx);
    }

    /// 把录入框里的文字同步给引擎，并把「自动空格」该补的空白真的插进框里。
    ///
    /// 空格是插在**光标处** (编辑器的 `insert` 会把光标移到插入内容之后)、走的是
    /// 不触发 `Change` 的静默路径，所以不会把 [`Self::on_capture_changed`] 再叫一遍；
    /// 引擎那边早就把这个位置算成「已完成」了，插进去只是让录入框与文章区看起来一致。
    fn sync_capture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let capture = self.typing.capture.clone();
        let text = capture.read(cx).value().to_string();
        let Some(session) = self.session.as_mut() else {
            return;
        };
        session.sync_from_text(&text);
        let fill = session.take_pending_auto_space();
        if !fill.is_empty() {
            capture.update(cx, |state, cx| state.insert(fill, window, cx));
        }
    }

    /// 把某篇文章设为打字页的当前文章，并切到打字页。
    pub fn type_article(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(article) = self.repo.get(id).cloned() else {
            self.set_error("文章不存在，可能刚被删除", cx);
            return;
        };
        self.open_article(article, window, cx);
        self.set_page(Page::Typing, window, cx);
        // 顶栏那对「打字 / 文章 / 设置」要跟着切：从文章列表右键「打字」进来时走的
        // 是这条路，按钮自己的 on_select 不会响。**同步只能放在这里，不能放进
        // set_page** —— 按钮派发 on_select 时它还处在自己的更新里，回调里再 update
        // 它一次就是「更新一个正在更新的实体」，GPUI 会直接 abort。
        self.nav_switch.update(cx, |switch, cx| {
            switch.set_selected(Page::Typing.index(), cx)
        });
    }

    pub fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.session.as_mut() {
            session.reset();
        }
        self.typing
            .capture
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.typing.reset_measure();
        let unit = self.current_unit();
        self.typing.last_unit = unit;
        self.refresh_activity(window, cx);
        self.set_status("已重来：成绩清零，回到文章开头", cx);
        cx.notify();
    }

    pub fn on_capture_changed(
        &mut self,
        state: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = state.read(cx).value().to_string();
        let now = Instant::now();
        if !text.is_empty() && !self.typing.typed_any {
            self.typing.typed_any = true;
            self.typing.pos_since = now;
        }
        let hint_mode = self.hint_mode();
        let previous_pos = self
            .session
            .as_ref()
            .map(|session| session.pos)
            .unwrap_or(0);
        self.sync_capture(window, cx);
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let pos = session.pos;
        // 打得慢才打对的字词：同一位置停留超过阈值。
        if pos > previous_pos {
            let threshold = 2200.0 + self.typing.last_unit.chars().count() as f64 * 260.0;
            let spent = now
                .saturating_duration_since(self.typing.pos_since)
                .as_secs_f64();
            if spent * 1000.0 > threshold && !self.typing.last_unit.is_empty() {
                self.typing
                    .pending_unfamiliar
                    .push(self.typing.last_unit.clone());
            }
            self.typing.pos_since = now;
            self.typing.last_unit = session
                .current_hint(hint_mode)
                .map(|hint| hint.text)
                .unwrap_or_default();
        } else if pos < previous_pos {
            self.typing.pos_since = now;
            self.typing.last_unit = session
                .current_hint(hint_mode)
                .map(|hint| hint.text)
                .unwrap_or_default();
        }
        // 打错的字词：按当前高亮粒度现算。
        let errors = session.error_units(hint_mode);
        for word in errors {
            if self.typing.noted_errors.insert(word.clone()) {
                self.typing.pending_unfamiliar.push(word);
            }
        }
        if session.take_just_finished() {
            let metrics = session.metrics(now);
            let title = self
                .article
                .as_ref()
                .map(|article| article.title.clone())
                .unwrap_or_default();
            let article_id = self.article.as_ref().map(|article| article.id.clone());
            let mut problems: Vec<String> = Vec::new();
            if let Some(id) = article_id
                && let Err(error) = self.repo.update_best(&id, metrics.cpm)
            {
                problems.push(format!("保存最佳成绩失败：{error}"));
            }
            let words = std::mem::take(&mut self.typing.pending_unfamiliar);
            if !words.is_empty() {
                match self.repo.add_unfamiliar(&words) {
                    Ok(true) => self.refresh_unfamiliar_view(window, cx),
                    Ok(false) => {}
                    Err(error) => problems.push(format!("保存不熟字词失败：{error}")),
                }
            }
            let summary = format!(
                "《{title}》已打完：速度 {:.1} 字/分，正确率 {:.1}%，用时 {}",
                metrics.cpm,
                metrics.accuracy * 100.0,
                crate::typing::format_duration(metrics.elapsed)
            );
            if problems.is_empty() {
                self.set_status(summary, cx);
            } else {
                self.set_error(format!("{summary}；{}", problems.join("；")), cx);
            }
        }
        cx.notify();
    }

    pub fn refresh_activity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (paused, refocus) = crate::typing::pause_and_refocus(
            self.page == Page::Typing,
            window.is_window_active(),
            self.typing.capture_focus.is_focused(window),
        );
        if let Some(session) = self.session.as_mut() {
            let was_paused = session.is_paused();
            session.set_paused(paused, Instant::now());
            if !paused && was_paused {
                // 暂停的那段时间不算「打了半天」。
                self.typing.pos_since = Instant::now();
            }
        }
        if refocus {
            // 焦点在别处时，延时把焦点还给录入框。
            let capture = self.typing.capture.clone();
            cx.defer_in(window, move |_this, window, cx| {
                if !AnyInputState::from(capture.clone())
                    .focus_handle(cx)
                    .is_focused(window)
                {
                    capture.update(cx, |state, cx| state.focus(window, cx));
                }
            });
        }
        self.keys.set_active(!paused);
        cx.notify();
    }

    pub fn drain_key_presses(&mut self, cx: &mut Context<Self>) {
        let presses = self.keys.take();
        if presses.is_empty() {
            return;
        }
        let Some(session) = self.session.as_mut() else {
            return;
        };
        let now = Instant::now();
        for press in presses {
            session.note_key(classify(press.vk, press.shortcut), now);
        }
        cx.notify();
    }

    pub fn refresh_unfamiliar_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self
            .repo
            .items()
            .iter()
            .find(|article| article.title == UNFAMILIAR_TITLE || article.is_unfamiliar())
            .map(|article| article.content.clone())
            .unwrap_or_default();
        self.unfamiliar_view
            .update(cx, |state, cx| state.set_value(text, window, cx));
    }

    // ---------------------------------------------------------------- 事件动作

    fn on_page_button(&mut self, label: &str, window: &mut Window, cx: &mut Context<Self>) {
        match label {
            "导入文章" => self.pick_import(cx),
            "恢复内置" => {
                let added = self.repo.restore_seeds();
                self.set_status(
                    if added == 0 {
                        "内置文章都在，没有需要恢复的".to_string()
                    } else {
                        format!("已恢复 {added} 篇内置文章")
                    },
                    cx,
                );
            }
            "撤销删除" => match self.repo.undo_delete() {
                Ok(Some(title)) => {
                    self.refresh_unfamiliar_view(window, cx);
                    self.set_status(format!("已恢复《{title}》"), cx);
                    cx.notify();
                }
                Ok(None) => self.set_status("没有可撤销的删除", cx),
                Err(error) => self.set_error(format!("撤销失败：{error}"), cx),
            },
            "导出" => self.export_editor(cx),
            "填充到目标字词" => self.fill_target_words(window, cx),
            "清空" => {
                if self.editor.is_empty(cx) {
                    self.set_status("编辑器已经是空的", cx);
                } else {
                    self.open_confirm(
                        "清空文章编辑",
                        "确定要清空「文章编辑」里的标题与内容吗？",
                        ConfirmAction::ClearArticleEditor,
                        cx,
                    );
                }
            }
            _ => {}
        }
    }

    fn pick_import(&mut self, cx: &mut Context<Self>) {
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(SharedString::from("选择要导入的文章 (.txt / .md)")),
        };
        let receiver = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                this.update_in(cx, |this, window, cx| this.import_paths(paths, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    pub fn import_paths(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut batch = ImportBatch::default();
        for path in paths {
            let is_text = path.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("txt")
                    || ext.eq_ignore_ascii_case("md")
                    || ext.eq_ignore_ascii_case("markdown")
            });
            if !is_text {
                batch.skipped += 1;
                continue;
            }
            match crate::article::prepare_import(&path) {
                Ok(pending) => batch.queue.push_back(pending),
                Err(error) => {
                    batch.failed += 1;
                    crate::applog::write(&format!("读取导入文件失败：{}：{error}", path.display()));
                    batch.errors.push(format!("{}：{error}", path.display()));
                }
            }
        }
        self.import_batch = Some(batch);
        self.continue_import(window, cx);
    }

    /// 依次导入：普通文件直接落盘，超长的先弹确认，确认或取消后接着下一篇。
    fn continue_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        loop {
            let Some(next) = self
                .import_batch
                .as_mut()
                .and_then(|batch| batch.queue.pop_front())
            else {
                self.finish_import(window, cx);
                return;
            };
            if next.truncated {
                let title = format!("导入《{}》会被截断", next.title);
                let message = next.truncated_message();
                if let Some(batch) = self.import_batch.as_mut() {
                    batch.pending = Some(next);
                }
                self.open_confirm(title, message, ConfirmAction::TruncatedImport, cx);
                return;
            }
            self.save_import(next);
        }
    }

    /// 落盘一篇已经确认过的导入；失败只记在批次里，等收尾一次性提示。
    fn save_import(&mut self, pending: PendingImport) {
        let title = pending.title.clone();
        let truncated = pending.truncated;
        let outcome = self.repo.commit_import(pending);
        let Some(batch) = self.import_batch.as_mut() else {
            return;
        };
        match outcome {
            Ok(id) => {
                batch.imported += 1;
                if truncated {
                    batch.truncated += 1;
                }
                batch.last_id = Some(id);
            }
            Err(error) => {
                batch.failed += 1;
                crate::applog::write(&format!("保存导入文章失败：《{title}》：{error}"));
                batch.errors.push(format!("《{title}》：{error}"));
            }
        }
    }

    /// 一批导入处理完：把最后一篇载入编辑器，并在状态栏交代总数与截断情况。
    fn finish_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(batch) = self.import_batch.take() else {
            return;
        };
        if let Some(id) = batch.last_id.as_deref()
            && let Some(article) = self.repo.get(id).cloned()
        {
            self.editor.load(&article, window, cx);
        }
        let mut parts: Vec<String> = Vec::new();
        if batch.imported > 0 {
            parts.push(format!("已导入 {} 篇", batch.imported));
            if batch.truncated > 0 {
                parts.push(format!(
                    "其中 {} 篇超过 {} 字，已按上限保留",
                    batch.truncated,
                    crate::article::IMPORT_CHAR_CAP
                ));
            }
        }
        if batch.cancelled > 0 {
            parts.push(format!("取消 {} 篇超长文章", batch.cancelled));
        }
        if batch.skipped > 0 {
            parts.push(format!("跳过 {} 个非文本文件", batch.skipped));
        }
        if batch.failed > 0 {
            let first = batch.errors.first().cloned().unwrap_or_default();
            parts.push(format!("{} 个文件导入失败：{first}", batch.failed));
        }
        if parts.is_empty() {
            self.set_status("没有可导入的文件", cx);
        } else if batch.imported == 0 && (batch.failed > 0 || batch.skipped > 0) {
            let mut message = parts.join("；");
            if batch.skipped > 0 && batch.failed == 0 {
                message.push_str("：只支持纯文本 (.txt) 与 Markdown (.md) 文件");
            }
            self.set_error(message, cx);
        } else {
            self.set_status(parts.join("；"), cx);
        }
        cx.notify();
    }

    fn save_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.editor.title_text(cx);
        let content = self.editor.content_text(cx);
        if title.is_empty() {
            self.set_error("保存失败：文章标题不能为空", cx);
            return;
        }
        if content.trim().is_empty() {
            self.set_error("保存失败：文章内容不能为空", cx);
            return;
        }
        // 标题只要在文章列表里出现过就确认，正在编辑的同一篇也算 —— 避免
        // 手滑把已有正文覆盖掉。
        if self.repo.title_exists(&title, None) {
            self.open_confirm(
                "覆盖保存",
                format!("文章列表里已经有《{title}》。继续保存会覆盖那一篇的内容，确定要覆盖吗？"),
                ConfirmAction::OverwriteArticle,
                cx,
            );
            return;
        }
        self.apply_save_editor(window, cx);
    }

    pub fn apply_save_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.editor.title_text(cx);
        let content = self.editor.content_text(cx);
        match self.repo.save_by_title(&title, &content) {
            Ok(id) => {
                self.editor.loaded_id = Some(id.clone());
                if let Some(article) = self.repo.get(&id).cloned() {
                    self.editor.load(&article, window, cx);
                }
                if self.repo.get(&id).is_some_and(|article| {
                    article.is_unfamiliar() || article.title == UNFAMILIAR_TITLE
                }) {
                    self.refresh_unfamiliar_view(window, cx);
                }
                // 保存的正是正在练的那一篇：重新载入新正文并从头开始，
                // 否则打字页还停在旧正文上，进度也对不上。
                let current = self
                    .base_article
                    .as_ref()
                    .is_some_and(|article| article.id == id)
                    .then(|| self.repo.get(&id).cloned())
                    .flatten();
                match current {
                    Some(article) => {
                        self.config.last_article = id;
                        self.base_article = Some(article.clone());
                        self.start_practice(&article, window, cx);
                        self.save_config(cx);
                        self.set_status(format!("已保存《{title}》并重新载入，进度已重置"), cx);
                    }
                    None => self.set_status(format!("已保存《{title}》"), cx),
                }
                cx.notify();
            }
            Err(error) => self.set_error(format!("保存失败：{error}"), cx),
        }
    }

    fn export_editor(&mut self, cx: &mut Context<Self>) {
        let title = self.editor.title_text(cx);
        let content = self.editor.content_text(cx);
        if content.trim().is_empty() {
            self.set_error("导出失败：文章内容为空", cx);
            return;
        }
        let suggested = format!("{}.txt", if title.is_empty() { "文章" } else { &title });
        let directory = self.paths.articles.clone();
        let receiver = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn(async move |this, cx| match receiver.await {
            Ok(Ok(Some(path))) => match std::fs::write(&path, content.as_bytes()) {
                Ok(()) => this
                    .update(cx, |this: &mut AppView, cx| {
                        this.set_status(format!("已导出到 {}", path.display()), cx);
                    })
                    .ok(),
                Err(error) => this
                    .update(cx, |this: &mut AppView, cx| {
                        this.set_error(format!("导出失败：{error}"), cx);
                    })
                    .ok(),
            },
            Ok(Ok(None)) => None,
            Ok(Err(error)) => this
                .update(cx, |this: &mut AppView, cx| {
                    this.set_error(format!("打开保存对话框失败：{error}"), cx);
                })
                .ok(),
            Err(_) => None,
        })
        .detach();
    }

    /// 「填充到目标字词」：把「文章内容」输入框里的正文原样填进「AI 生成 → 目标字词」。
    ///
    /// 只看这个输入框，不回退到当前练习文章：按钮就在「文章编辑」里，用户填的就是它。
    fn fill_target_words(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let content = self.editor.content_text(cx);
        if content.trim().is_empty() {
            self.set_error("文章内容为空，没有可填充的内容", cx);
            return;
        }
        self.ai.units.set(content, window, cx);
        // 和右键「编辑」滚到「文章编辑」一样，填完把「AI 生成」这一节带到眼前。
        self.article_sections.select(2, cx);
        self.set_status("已把「文章内容」填充到「目标字词」", cx);
    }

    pub fn open_confirm(
        &mut self,
        title: impl Into<SharedString>,
        message: impl Into<SharedString>,
        action: ConfirmAction,
        cx: &mut Context<Self>,
    ) {
        self.dialog_sub = None;
        self.dialog = Some(DialogState::Confirm {
            title: title.into(),
            message: message.into(),
            action,
        });
        cx.notify();
    }

    /// 关掉对话框。导入截断的确认框被关掉 (= 点「取消」或按 Esc) 时，
    /// 这一篇不落盘，接着处理批次里的下一篇。
    pub fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cancelled_import = matches!(
            &self.dialog,
            Some(DialogState::Confirm {
                action: ConfirmAction::TruncatedImport,
                ..
            })
        );
        self.dialog = None;
        self.dialog_sub = None;
        if cancelled_import {
            let cancelled = self
                .import_batch
                .as_mut()
                .is_some_and(|batch| batch.pending.take().is_some());
            if cancelled && let Some(batch) = self.import_batch.as_mut() {
                batch.cancelled += 1;
            }
            self.continue_import(window, cx);
        }
        cx.notify();
    }

    pub fn confirm_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        self.dialog_sub = None;
        match dialog {
            DialogState::RenameArticle { id, input } => {
                let title = input.text(cx);
                match self.repo.rename(&id, &title) {
                    Ok(()) => {
                        self.set_status(format!("已重命名为《{}》", title.trim()), cx);
                        if self.editor.loaded_id.as_deref() == Some(id.as_str())
                            && let Some(article) = self.repo.get(&id).cloned()
                        {
                            self.editor.load(&article, window, cx);
                        }
                        if self.base_article.as_ref().is_some_and(|a| a.id == id)
                            && let Some(article) = self.repo.get(&id).cloned()
                        {
                            // 只改标题：练习文本那份是派生出来的，正文不能换成原文。
                            if let Some(current) = self.article.as_mut() {
                                current.title = article.title.clone();
                            }
                            self.base_article = Some(article);
                        }
                    }
                    Err(error) => self.set_error(format!("重命名失败：{error}"), cx),
                }
            }
            DialogState::RenameProvider { old_name, input } => {
                let new_name = input.text(cx).trim().to_string();
                if new_name.is_empty() {
                    self.set_error("配置名称不能为空", cx);
                } else if self.config.ai.iter().any(|p| p.name == new_name) {
                    self.set_error("已经有同名配置", cx);
                } else if let Some(provider) =
                    self.config.ai.iter_mut().find(|p| p.name == old_name)
                {
                    provider.name = new_name.clone();
                    if self.config.ui.ai_provider == old_name {
                        self.config.ui.ai_provider = new_name.clone();
                    }
                    // 模型缓存按「地址 + Key」存，改名不影响它，`sync_ai_providers`
                    // 会按新名字把同一份缓存重新装上。
                    self.sync_ai_providers(cx);
                    self.save_config(cx);
                    self.set_status(format!("配置已重命名为「{new_name}」"), cx);
                }
            }
            DialogState::Confirm { action, .. } => match action {
                ConfirmAction::OverwriteArticle => self.apply_save_editor(window, cx),
                ConfirmAction::ClearArticleEditor => {
                    self.editor.clear(window, cx);
                    self.set_status("已清空文章编辑", cx);
                }
                ConfirmAction::TruncatedImport => {
                    let pending = self
                        .import_batch
                        .as_mut()
                        .and_then(|batch| batch.pending.take());
                    if let Some(pending) = pending {
                        self.save_import(pending);
                    }
                    self.continue_import(window, cx);
                }
            },
        }
        cx.notify();
    }

    pub fn confirm_enabled(&self, cx: &App) -> bool {
        match &self.dialog {
            Some(DialogState::RenameArticle { id, input }) => {
                let title = input.text(cx);
                let title = title.trim();
                let current = self
                    .repo
                    .get(id)
                    .map(|article| article.title.as_str())
                    .unwrap_or_default();
                !title.is_empty() && title != current && !self.repo.title_exists(title, Some(id))
            }
            Some(DialogState::RenameProvider { old_name, input }) => {
                let name = input.text(cx);
                let name = name.trim();
                !name.is_empty()
                    && (name == old_name || !self.config.ai.iter().any(|p| p.name == name))
            }
            Some(DialogState::Confirm { .. }) => true,
            None => false,
        }
    }

    /// 把模型下拉切到 `name` 这份配置的模型列表：有缓存就直接用，没有就后台拉取。
    ///
    /// 启动时不调用这里：只在切换配置、新增配置与手动「刷新模型」时才发请求。
    /// 失败只写 [`AiPanel::model_error`]，不动全局状态栏。
    fn load_ai_models(&mut self, name: String, cx: &mut Context<Self>) {
        if name.is_empty() {
            return;
        }
        let Some(provider) = self.config.ai_provider(&name).cloned() else {
            return;
        };
        // 缓存与去重都按「地址 + Key」算：同名配置换了地址或 Key 就该重新拉。
        let key = provider.cache_key();
        if let Some(models) = self.ai.model_cache.get(&key).cloned() {
            self.ai.model_error = None;
            self.apply_model_options(&name, &models, cx);
            return;
        }
        if self.ai.model_loading.contains(&key) {
            return;
        }
        self.ai.model_loading.insert(key.clone());
        self.ai.model_error = None;
        self.ai.model_options.clear();
        self.ai.model.update(cx, |select, cx| {
            select.set_options(Vec::<String>::new(), cx);
            select.clear_selected(cx);
        });
        self.run_background(
            cx,
            move || crate::ai::fetch_models(&provider),
            move |this, result, _window, cx| {
                this.ai.model_loading.remove(&key);
                // 回来时再认一次：配置可能被删掉、改名，也可能换了地址或 Key。
                let unchanged = this
                    .config
                    .ai_provider(&name)
                    .is_some_and(|provider| provider.cache_key() == key);
                match result {
                    Ok(models) => {
                        if unchanged {
                            this.ai.model_cache.insert(key.clone(), models.clone());
                        }
                        if unchanged && this.config.ui.ai_provider == name {
                            this.ai.model_error = None;
                            this.apply_model_options(&name, &models, cx);
                        }
                    }
                    Err(error) => {
                        crate::applog::write(&format!("获取模型列表失败：{name}：{error}"));
                        // 只有仍是当前配置时才把错误摆到面板上，过期的失败直接丢掉。
                        if unchanged && this.config.ui.ai_provider == name {
                            this.ai.model_error = Some(format!("获取模型列表失败：{error}").into());
                        }
                    }
                }
                cx.notify();
            },
        );
    }

    /// 「刷新模型」：跳过缓存，重新请求当前配置的模型列表。
    pub fn refresh_ai_models(&mut self, cx: &mut Context<Self>) {
        let name = self.config.ui.ai_provider.clone();
        let Some(provider) = self.config.ai_provider(&name).cloned() else {
            self.ai.model_error = Some("还没有 AI 配置，先到「设置 → AI 配置」新增一条".into());
            cx.notify();
            return;
        };
        self.ai.model_cache.remove(&provider.cache_key());
        self.load_ai_models(name, cx);
    }

    /// 当前配置的模型列表是否正在拉取。
    pub fn ai_models_loading(&self) -> bool {
        self.config
            .ai_provider(&self.config.ui.ai_provider)
            .is_some_and(|provider| self.ai.model_loading.contains(&provider.cache_key()))
    }

    /// 把服务端返回的模型列表装进下拉框；当前模型不在名单里时按需选第一个。
    fn apply_model_options(&mut self, name: &str, models: &[String], cx: &mut Context<Self>) {
        if self.config.ui.ai_provider != name {
            return;
        }
        let current = self.config.ui.ai_model.clone();
        let found = models.iter().position(|model| *model == current);
        let fallback = (!self.ai.manual_model && !models.is_empty()).then_some(0);
        let selected = found.or(fallback);
        self.ai.model_options = models.to_vec();
        self.ai.model.update(cx, |select, cx| {
            select.set_options(models.iter().map(|s| s.as_str()), cx);
            match selected {
                Some(index) => select.set_selected(index, cx),
                None => select.clear_selected(cx),
            }
        });
        if !self.ai.manual_model
            && let Some(model) = selected.and_then(|index| models.get(index))
            && self.config.ui.ai_model != *model
        {
            self.config.ui.ai_model = model.clone();
            self.save_config(cx);
        }
        cx.notify();
    }

    /// 从手动输入切回下拉时，若下拉还没选中，就用第一个服务端模型补上。
    fn ensure_model_selected(&mut self, cx: &mut Context<Self>) {
        if self.ai.model.read(cx).selected_index().is_some() {
            return;
        }
        let Some(model) = self.ai.model_options.first().cloned() else {
            return;
        };
        self.ai
            .model
            .update(cx, |select, cx| select.set_selected(0, cx));
        self.config.ui.ai_model = model;
    }

    fn clear_model_options(&mut self, cx: &mut Context<Self>) {
        self.ai.model_options.clear();
        self.ai.model.update(cx, |select, cx| {
            select.set_options(Vec::<String>::new(), cx);
            select.clear_selected(cx);
        });
        cx.notify();
    }

    pub fn sync_ai_providers(&mut self, cx: &mut Context<Self>) {
        let names: Vec<String> = self.config.ai.iter().map(|p| p.name.clone()).collect();
        self.ai.provider_names = names.clone();
        self.ai.provider.update(cx, |select, cx| {
            select.set_options(names.iter().map(|s| s.as_str()), cx);
        });
        if names.is_empty() {
            self.config.ui.ai_provider.clear();
            self.ai
                .provider
                .update(cx, |select, cx| select.clear_selected(cx));
            self.clear_model_options(cx);
            return;
        }
        if !names.contains(&self.config.ui.ai_provider) {
            self.config.ui.ai_provider = names[0].clone();
        }
        if let Some(index) = names
            .iter()
            .position(|name| name == &self.config.ui.ai_provider)
        {
            self.ai
                .provider
                .update(cx, |select, cx| select.set_selected(index, cx));
        }
        // 只应用已有缓存，不发请求：切换配置时由下拉自己的回调去拉，新增配置时用
        // 「测试」刚拿到的名单，删除 / 改名后就等用户点「刷新模型」。
        let name = self.config.ui.ai_provider.clone();
        let cached = self
            .config
            .ai_provider(&name)
            .and_then(|provider| self.ai.model_cache.get(&provider.cache_key()).cloned());
        match cached {
            Some(models) => self.apply_model_options(&name, &models, cx),
            None => self.clear_model_options(cx),
        }
    }

    /// 「新增配置」与「复制」共用的一行：三个输入框 + 测试 / 保存 / 取消。
    fn pending_ai_row(
        window: &mut Window,
        cx: &mut Context<Self>,
        name: String,
        base_url: String,
        api_key: String,
    ) -> PendingAi {
        let name = TextField::small(window, cx, name, "不可留空");
        let base_url = TextField::small(window, cx, base_url, "例如 https://api.deepseek.com");
        let api_key = TextField::small_masked(window, cx, api_key, "例如 e510a3e3xxxxxxxx");
        // 这一行是输入状态，右键不弹输入框自己的剪切 / 粘贴菜单。
        for field in [&name, &base_url, &api_key] {
            field
                .state
                .update(cx, |state, _| state.set_context_menu_enabled(false));
        }
        let weak = cx.entity().downgrade();
        let test_button = {
            let weak = weak.clone();
            cx.new(|_| {
                GradientButton::new()
                    .with_size(gpui_kit::component::Size::Small)
                    .label("测试")
                    .on_click(move |_, _, cx| {
                        weak.update(cx, |this, cx| this.test_and_add_ai(cx)).ok();
                    })
            })
        };
        let save_button = {
            let weak = weak.clone();
            cx.new(|_| {
                GradientButton::new()
                    .with_size(gpui_kit::component::Size::Small)
                    .label("保存")
                    .on_click(move |_, _, cx| {
                        weak.update(cx, |this, cx| this.save_pending_ai(cx)).ok();
                    })
            })
        };
        let cancel_button = {
            let weak = weak;
            cx.new(|_| {
                GradientButton::new()
                    .with_size(gpui_kit::component::Size::Small)
                    .label("取消")
                    .on_click(move |_, _, cx| {
                        weak.update(cx, |this, cx| this.cancel_add_ai(cx)).ok();
                    })
            })
        };
        PendingAi {
            name,
            base_url,
            api_key,
            test_button,
            save_button,
            cancel_button,
        }
    }

    pub fn begin_add_ai(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.pending_ai.is_some() {
            self.set_status("先把正在填写的那条配置处理完", cx);
            return;
        }
        self.settings.pending_ai = Some(Self::pending_ai_row(
            window,
            cx,
            String::new(),
            String::new(),
            String::new(),
        ));
        self.settings.pending_ai_error = None;
        cx.notify();
    }

    /// 右键「复制」：新建一条待添加的配置，三个字段按原条目填好，名称加序号后缀。
    pub fn duplicate_ai(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.pending_ai.is_some() {
            self.set_status("先把正在填写的那条配置处理完", cx);
            return;
        }
        let Some(provider) = self.config.ai_provider(name).cloned() else {
            return;
        };
        let mut index = 2;
        let mut copy_name = format!("{} {index}", provider.name);
        while self.config.ai.iter().any(|p| p.name == copy_name) {
            index += 1;
            copy_name = format!("{} {index}", provider.name);
        }
        self.settings.pending_ai = Some(Self::pending_ai_row(
            window,
            cx,
            copy_name,
            provider.base_url,
            provider.api_key,
        ));
        self.settings.pending_ai_error = None;
        self.set_status(
            format!(
                "已填入「{}」的副本，测试通过或直接保存后添加",
                provider.name
            ),
            cx,
        );
        cx.notify();
    }

    pub fn cancel_add_ai(&mut self, cx: &mut Context<Self>) {
        self.settings.pending_ai = None;
        self.settings.pending_ai_error = None;
        self.set_status("已取消新增配置", cx);
        cx.notify();
    }

    /// 校验「新增配置」那一行：只要求三个字段非空、名称不与已有配置重复。
    fn pending_ai_provider(&self, cx: &App) -> Result<AiProvider, String> {
        let Some(pending) = &self.settings.pending_ai else {
            return Err("没有正在填写的配置".into());
        };
        let name = pending.name.text(cx).trim().to_string();
        let base_url = pending.base_url.text(cx).trim().to_string();
        let api_key = pending.api_key.text(cx).trim().to_string();
        if name.is_empty() || base_url.is_empty() || api_key.is_empty() {
            return Err("配置名称、接口地址与 API Key 都不能为空".into());
        }
        if self.config.ai.iter().any(|provider| provider.name == name) {
            return Err(format!("已经有同名配置：{name}"));
        }
        Ok(AiProvider {
            name,
            base_url,
            api_key,
        })
    }

    /// 把「新增配置」那一行落库。`models` 为 `Some` 时顺带写进模型缓存；
    /// `None` 表示跳过 `/models` 测试，模型名单等用户点「刷新模型」。
    fn commit_pending_ai(
        &mut self,
        provider: AiProvider,
        models: Option<Vec<String>>,
        cx: &mut Context<Self>,
    ) {
        self.config.upsert_ai(provider.clone());
        if self.config.ui.ai_provider.is_empty() {
            self.config.ui.ai_provider = provider.name.clone();
        }
        if let Some(models) = models {
            self.ai.model_cache.insert(provider.cache_key(), models);
        }
        self.settings.pending_ai = None;
        self.settings.pending_ai_error = None;
        self.sync_ai_providers(cx);
        self.save_config(cx);
    }

    /// 「保存」：不测 `/models`，三个字段填好就加进去。
    ///
    /// 兼容不支持 `/models` 的 OpenAI 兼容服务：测试按钮还在，失败只显示在
    /// AI 配置区里，不会挡住保存。
    pub fn save_pending_ai(&mut self, cx: &mut Context<Self>) {
        if self.settings.testing_ai {
            return;
        }
        let provider = match self.pending_ai_provider(cx) {
            Ok(provider) => provider,
            Err(message) => {
                // 字段校验照常走状态栏；行内那一行只留给「测试失败」。
                self.settings.pending_ai_error = None;
                self.set_error(message, cx);
                return;
            }
        };
        let name = provider.name.clone();
        self.commit_pending_ai(provider, None, cx);
        self.set_status(format!("「{name}」已添加；点「刷新模型」获取模型列表"), cx);
    }

    pub fn test_and_add_ai(&mut self, cx: &mut Context<Self>) {
        if self.settings.testing_ai {
            return;
        }
        let provider = match self.pending_ai_provider(cx) {
            Ok(provider) => provider,
            Err(message) => {
                self.settings.pending_ai_error = None;
                self.set_error(message, cx);
                return;
            }
        };
        self.settings.testing_ai = true;
        self.settings.pending_ai_error = None;
        self.set_status("正在测试接口…", cx);
        let test = provider.clone();
        self.run_background(
            cx,
            move || crate::ai::fetch_models(&test),
            move |this, result, _window, cx| {
                this.settings.testing_ai = false;
                match result {
                    Ok(models) => {
                        // 测试期间用户点了「取消」：结果丢掉，不偷偷加配置。
                        if this.settings.pending_ai.is_none() {
                            cx.notify();
                            return;
                        }
                        let count = models.len();
                        let name = provider.name.clone();
                        this.commit_pending_ai(provider, Some(models), cx);
                        this.set_status(format!("「{name}」已添加：接口返回 {count} 个模型"), cx);
                    }
                    Err(error) => {
                        this.settings.pending_ai_error = Some(format!("测试失败：{error}").into());
                        cx.notify();
                    }
                }
            },
        );
    }

    pub fn remove_ai(&mut self, name: &str, cx: &mut Context<Self>) {
        // 缓存按「地址 + Key」存，删配置时顺手把那一份的缓存也清掉。
        let removed_key = self
            .config
            .ai_provider(name)
            .map(|provider| provider.cache_key());
        self.config.ai.retain(|provider| provider.name != name);
        if let Some(key) = removed_key {
            self.ai.model_cache.remove(&key);
            self.ai.model_loading.remove(&key);
        }
        self.ai.model_error = None;
        if self.config.ui.ai_provider == name {
            self.config.ui.ai_provider.clear();
        }
        self.sync_ai_providers(cx);
        self.save_config(cx);
        self.set_status(format!("已删除配置「{name}」"), cx);
    }

    pub fn rename_ai(&mut self, old_name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = TextField::new(window, cx, old_name, "新的配置名称", false);
        input.focus(window, cx);
        self.dialog_sub = Some(cx.subscribe(
            &input.state,
            |_this: &mut Self, _state, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        ));
        self.dialog = Some(DialogState::RenameProvider {
            old_name: old_name.to_string(),
            input,
        });
        cx.notify();
    }

    pub fn rename_article_dialog(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let current = self
            .repo
            .get(id)
            .map(|a| a.title.clone())
            .unwrap_or_default();
        let input = TextField::new(window, cx, current, "文章名称", false);
        input.focus(window, cx);
        self.dialog_sub = Some(cx.subscribe(
            &input.state,
            |_this: &mut Self, _state, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            },
        ));
        self.dialog = Some(DialogState::RenameArticle {
            id: id.to_string(),
            input,
        });
        cx.notify();
    }

    pub fn duplicate_article(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.repo.duplicate(id) {
            Ok(_) => self.set_status("已复制文章", cx),
            Err(error) => self.set_error(format!("复制失败：{error}"), cx),
        }
    }

    pub fn delete_article(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        // 删的是正在练的那一篇时，打字页要一起回到空状态，不能继续显示已删除的正文。
        let deleting_current = self
            .base_article
            .as_ref()
            .is_some_and(|article| article.id == id);
        match self.repo.delete(id) {
            Ok(()) => {
                self.refresh_unfamiliar_view(window, cx);
                if deleting_current {
                    self.base_article = None;
                    self.article = None;
                    self.session = None;
                    self.typing
                        .capture
                        .update(cx, |state, cx| state.set_value("", window, cx));
                    self.typing.reset_measure();
                    self.config.last_article.clear();
                    self.save_config(cx);
                    self.set_status("已删除当前文章，打字页已清空", cx);
                } else {
                    self.set_status("已删除文章，可用「撤销删除」恢复", cx);
                }
            }
            Err(error) => self.set_error(format!("删除失败：{error}"), cx),
        }
    }

    pub fn export_article(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(article) = self.repo.get(id).cloned() else {
            return;
        };
        let directory = self.paths.articles.clone();
        let suggested = format!("{}.txt", article.title);
        let receiver = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = receiver.await {
                match std::fs::write(&path, article.content.as_bytes()) {
                    Ok(()) => this
                        .update(cx, |this: &mut AppView, cx| {
                            this.set_status(format!("已导出到 {}", path.display()), cx);
                        })
                        .ok(),
                    Err(error) => this
                        .update(cx, |this: &mut AppView, cx| {
                            this.set_error(format!("导出失败：{error}"), cx);
                        })
                        .ok(),
                }
            } else {
                None
            }
        })
        .detach();
    }

    pub fn edit_article_in_editor(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(article) = self.repo.get(id).cloned() {
            self.editor.load(&article, window, cx);
            self.article_sections.select(1, cx);
            self.set_status(format!("已载入《{}》到文章编辑", article.title), cx);
        }
    }

    /// 「填充到目标字词」：把文章的正文原样填进「AI 生成 → 目标字词」。
    pub fn fill_article_to_target(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(article) = self.repo.get(id) else {
            return;
        };
        self.ai.units.set(article.content.clone(), window, cx);
        // 和右键「编辑」滚到「文章编辑」一样，填完把「AI 生成」这一节带到眼前。
        self.article_sections.select(2, cx);
        self.set_status(format!("已将《{}》填充到目标字词", article.title), cx);
    }

    // ---------------------------------------------------------------- 渲染

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.control || keystroke.modifiers.alt || keystroke.modifiers.platform {
            return;
        }
        if keystroke.key == "escape" {
            if self.dialog.is_some() {
                self.close_dialog(window, cx);
            } else if self.quick_settings_open {
                // Esc 先收起快捷设置，别把它当成「重来」。
                self.close_quick_settings(cx);
            } else if self.page == Page::Typing {
                self.restart(window, cx);
            }
            cx.stop_propagation();
        }
    }

    fn top_bar(&self) -> AnyElement {
        let palette = self.palette;
        h_flex()
            .id("top-bar")
            .h(px(layout::TOP_BAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .px(px(16.))
            .border_b_1()
            .border_color(palette.border)
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(8.))
                    .child(self.nav_switch.clone())
                    .child(self.left_toggle.clone()),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(8.))
                    // 没有右栏的页面不摆这枚开关：一枚灰掉的按钮只会让人以为控件坏了。
                    .when(self.page.has_right_panel(), |this| {
                        this.child(self.right_toggle.clone())
                    })
                    // 「快捷设置」只在打字页出现，位置在「浅色 / 深色」左边。
                    .when(self.page == Page::Typing, |this| {
                        this.child(self.quick_settings_button.clone())
                    })
                    .child(self.theme_switch.clone()),
            )
            .into_any_element()
    }

    fn status_bar(&self) -> AnyElement {
        let palette = self.palette;
        let dict = match &self.dict_status {
            DictStatus::None => "未加载码表".to_string(),
            DictStatus::Loading(path) => format!("正在加载 {path}"),
            DictStatus::Ready(stats) => format!(
                "{} · {} 条 · {} 字 · {} 词 · 最长 {} 码",
                stats.name, stats.entries, stats.chars, stats.words, stats.max_code_len
            ),
            DictStatus::Failed(_) => "码表加载失败".to_string(),
        };
        let count = self.repo.items().len();
        // 配置写盘失败一直挂在状态栏上：其它成功提示盖得掉 `status`，盖不掉这一条。
        let (message, color) = match &self.save_error {
            Some(error) => (error.clone(), palette.danger),
            None => (
                self.status.clone(),
                if self.status_error {
                    palette.danger
                } else {
                    palette.status_text
                },
            ),
        };
        div()
            .h(px(layout::STATUS_BAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_between()
            .px(px(16.))
            .text_xs()
            .text_color(color)
            .border_t_1()
            .border_color(palette.border)
            .child(div().truncate().child(message))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .ml(px(12.))
                    .gap(px(16.))
                    .text_color(palette.status_text)
                    .when(
                        self.session
                            .as_ref()
                            .is_some_and(|session| session.is_paused()),
                        |this| this.child(div().text_color(palette.danger).child("统计已暂停")),
                    )
                    .child(div().child(dict))
                    .child(div().child(format!("共 {count} 篇"))),
            )
            .into_any_element()
    }

    fn dialog_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(dialog) = &self.dialog else {
            return div().into_any_element();
        };
        let palette = self.palette;
        let (title, body, input, enabled) = match dialog {
            DialogState::RenameArticle { id, input } => {
                let valid = {
                    let value = input.text(cx);
                    let value = value.trim().to_string();
                    let current = self
                        .repo
                        .get(id)
                        .map(|article| article.title.clone())
                        .unwrap_or_default();
                    !value.is_empty()
                        && value != current
                        && !self.repo.title_exists(&value, Some(id))
                };
                ("重命名文章", None, Some(input.clone()), valid)
            }
            DialogState::RenameProvider { old_name, input } => {
                let value = input.text(cx);
                let value = value.trim().to_string();
                let valid = !value.is_empty()
                    && (value == *old_name
                        || !self.config.ai.iter().any(|provider| provider.name == value));
                ("重命名 AI 配置", None, Some(input.clone()), valid)
            }
            DialogState::Confirm { title, message, .. } => {
                (title.as_ref(), Some(message.clone()), None, true)
            }
        };

        div()
            .id("dialog-overlay")
            .absolute()
            .inset_0()
            .bg(gpui_kit::hsla(0., 0., 0., 0.45))
            .flex()
            .items_center()
            .justify_center()
            .child(
                v_flex()
                    .w(px(420.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(palette.border)
                    .bg(palette.body)
                    .p(px(20.))
                    .gap(px(12.))
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text)
                            .child(title.to_string()),
                    )
                    .when_some(body, |this, message| {
                        this.child(
                            div()
                                .text_sm()
                                .text_color(palette.muted)
                                .child(message.to_string()),
                        )
                    })
                    .when_some(input, |this, input| this.child(input.field.clone()))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_end()
                            .gap(px(8.))
                            .child(self.dialog_cancel.clone())
                            .child(if enabled {
                                self.dialog_confirm.clone()
                            } else {
                                self.dialog_confirm_disabled.clone()
                            }),
                    ),
            )
            .into_any_element()
    }
}

impl Render for AppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.titlebar.sync(window, self.mode.is_dark());
        // 记账：按键、计时、自动滚动。都在画之前做完，这一帧的数字才是新的。
        self.drain_key_presses(cx);
        if self
            .session
            .as_ref()
            .is_some_and(|session| session.is_counting())
        {
            self.now = Instant::now();
        }
        // 窄窗口自动收栏：先按当前宽度定档位，再让顶栏开关显示最终的显隐。
        self.sync_panel_band(window);
        let left_hidden = !self.left_visible(window);
        let right_hidden = !self.right_visible(window);
        self.left_toggle
            .update(cx, |toggle, cx| toggle.set_hidden(left_hidden, cx));
        self.right_toggle
            .update(cx, |toggle, cx| toggle.set_hidden(right_hidden, cx));
        let content = match self.page {
            Page::Typing => typing_page(self, window, cx),
            Page::Articles => articles_page(self, window, cx),
            Page::Settings => settings_page(self, window, cx),
        };
        let palette = self.palette;
        let mica = self.mica();
        let dialog = if self.dialog.is_some() {
            self.dialog_overlay(cx)
        } else {
            div().into_any_element()
        };

        div()
            .relative()
            .size_full()
            .on_key_down(cx.listener(Self::on_key_down))
            .when(!mica, |this| this.bg(palette.panel))
            .child(
                v_flex()
                    .size_full()
                    .child(self.top_bar())
                    .child(
                        div()
                            .flex_1()
                            .min_h(px(0.))
                            .w_full()
                            // 窄窗口里手动打开侧栏时内容可能比可用高度更高：裁在这一层，
                            // 别让侧栏的字画到状态栏上。
                            .overflow_hidden()
                            .bg(palette.body)
                            .child(content),
                    )
                    .child(self.status_bar()),
            )
            .child(dialog)
    }
}

/// 启动时的坏消息：配置读不出来、文章文件损坏被跳过。
///
/// 状态栏只有一行，超过三个损坏文件时只点名前三个，其余用数量带过。
fn startup_warning(
    config_warning: Option<String>,
    corrupt: &[(PathBuf, String)],
) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(warning) = config_warning {
        parts.push(warning);
    }
    if !corrupt.is_empty() {
        let names: Vec<String> = corrupt
            .iter()
            .take(3)
            .map(|(path, _)| {
                path.file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.display().to_string())
            })
            .collect();
        let mut text = format!(
            "{} 篇文章文件损坏，已跳过：{}",
            corrupt.len(),
            names.join("、")
        );
        if corrupt.len() > names.len() {
            text.push_str(" 等");
        }
        parts.push(text);
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("；"))
    }
}

/// 文章页 / 设置页上那些触发统一动作的普通按钮。
fn page_button(
    cx: &mut Context<AppView>,
    label: &'static str,
    weak: WeakEntity<AppView>,
) -> Entity<GradientButton> {
    cx.new(|_| {
        GradientButton::new()
            .label(label)
            .on_click(move |_, window, cx| {
                weak.update(cx, |this, cx| this.on_page_button(label, window, cx))
                    .ok();
            })
    })
}

pub fn row_menu(id: String, menu: PopupMenu, weak: WeakEntity<AppView>, danger: Hsla) -> PopupMenu {
    let view_type = weak.clone();
    let view_edit = weak.clone();
    let view_copy = weak.clone();
    let view_rename = weak.clone();
    let view_export = weak.clone();
    let view_fill = weak.clone();
    let view_delete = weak.clone();
    let id_type = id.clone();
    let id_edit = id.clone();
    let id_copy = id.clone();
    let id_rename = id.clone();
    let id_export = id.clone();
    let id_fill = id.clone();
    let id_delete = id.clone();
    menu.item(PopupMenuItem::new("打字").on_click(move |_, window, cx| {
        view_type
            .update(cx, |this, cx| this.type_article(&id_type, window, cx))
            .ok();
    }))
    .item(PopupMenuItem::new("编辑").on_click(move |_, window, cx| {
        view_edit
            .update(cx, |this, cx| {
                this.edit_article_in_editor(&id_edit, window, cx)
            })
            .ok();
    }))
    .item(PopupMenuItem::new("复制").on_click(move |_, _, cx| {
        view_copy
            .update(cx, |this, cx| this.duplicate_article(&id_copy, cx))
            .ok();
    }))
    .item(PopupMenuItem::new("重命名").on_click(move |_, window, cx| {
        view_rename
            .update(cx, |this, cx| {
                this.rename_article_dialog(&id_rename, window, cx)
            })
            .ok();
    }))
    .item(PopupMenuItem::new("导出").on_click(move |_, _, cx| {
        view_export
            .update(cx, |this, cx| this.export_article(&id_export, cx))
            .ok();
    }))
    .item(
        PopupMenuItem::new("填充到目标字词").on_click(move |_, window, cx| {
            view_fill
                .update(cx, |this, cx| {
                    this.fill_article_to_target(&id_fill, window, cx)
                })
                .ok();
        }),
    )
    .separator()
    .item(
        PopupMenuItem::element(move |_, _| div().text_color(danger).child("删除文章")).on_click(
            move |_, window, cx| {
                view_delete
                    .update(cx, |this, cx| this.delete_article(&id_delete, window, cx))
                    .ok();
            },
        ),
    )
}

/// 一枚样式库的渐变描边按钮：统一 Medium 尺寸，点击转发给视图方法。
fn sk_button(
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
