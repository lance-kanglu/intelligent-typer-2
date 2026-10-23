//! 各页面的面板状态：文章编辑器、AI 面板、快捷设置、设置表单与码表面板。
//!
//! 这里只放「持有哪些控件、怎么从配置同步」的状态与构造；触发动作的方法仍挂在
//! [`AppView`] 上，从 app.rs 拆出来是为了让那个文件只留跨域的核心。

use std::collections::{HashMap, HashSet};

use gpui_kit::*;
use gpui_kit_skeuomorph::{ChoiceCheckbox, ChoiceRadioGroup, GradientButton, GradientSelect};

use crate::app::AppView;
use crate::article::{Article, ArticleSource, OrderMode};
use crate::config::{
    AiCacheKey, AutoSpaceMode, Config, FontTier, InputHeightMode, Paths, UiConfig,
};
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
    /// 「获取」：只拉当前配置，不看缓存。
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

/// AI 面板里「配置」「模型」下拉的宽度。
const AI_SELECT_WIDTH: f32 = 220.;
/// AI 面板里「覆盖要求」「思考强度」下拉的宽度。
const AI_PARAM_SELECT_WIDTH: f32 = 160.;
/// 设置页五个「打字」下拉的宽度。
const SETTINGS_SELECT_WIDTH: f32 = 200.;

impl AiPanel {
    pub(crate) fn new(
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
    pub(crate) fn new(
        cx: &mut Context<AppView>,
        weak: WeakEntity<AppView>,
        config: &Config,
    ) -> Self {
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
                GradientSelect::new(
                    px(SETTINGS_SELECT_WIDTH),
                    FontTier::all().map(|tier| tier.label()),
                )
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
                GradientSelect::new(
                    px(SETTINGS_SELECT_WIDTH),
                    OrderMode::all().map(|mode| mode.label()),
                )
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
                GradientSelect::new(
                    px(SETTINGS_SELECT_WIDTH),
                    HintMode::all().map(|mode| mode.label()),
                )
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
                GradientSelect::new(
                    px(SETTINGS_SELECT_WIDTH),
                    AutoSpaceMode::all().map(|mode| mode.label()),
                )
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
                GradientSelect::new(
                    px(SETTINGS_SELECT_WIDTH),
                    InputHeightMode::all().map(|mode| mode.label()),
                )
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
