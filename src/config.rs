//! 应用配置、数据目录与界面选项。

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::article::OrderMode;
use crate::typing::HintMode;

/// 路径在输入框与 `config.json` 里的写法：统一按 Windows 的反斜杠。
///
/// 本项目只支持 Windows target，见 `src/main.rs` 顶部的 `compile_error!`。
pub fn native_path(path: &Path) -> String {
    path.display().to_string().replace('/', "\\")
}

/// 应用的数据目录布局。
#[derive(Clone, Debug)]
pub struct Paths {
    /// `%APPDATA%\intelligent-typer-2`
    pub root: PathBuf,
    pub articles: PathBuf,
    pub config: PathBuf,
    pub seed: PathBuf,
    pub schemas: PathBuf,
    /// 在线解释的本地缓存：一个词条一个 JSON 文件，不设上限。
    pub explain_cache: PathBuf,
}

impl Paths {
    /// 解析一次就往下传：启动流程里只有 `main` 调它，失败直接报错而不是默默
    /// 退回当前目录 —— 那样配置、文章与缓存会散落到工作目录里，用户也找不到。
    pub fn resolve() -> Result<Self> {
        let data_dir = dirs::data_dir().context("找不到系统数据目录 (APPDATA)")?;
        let root = data_dir.join("intelligent-typer-2");
        let articles = root.join("articles");
        let seed = root.join("seed");
        let schemas = root.join("schemas");
        let explain_cache = root.join("explain-cache");
        for dir in [&root, &articles, &seed, &schemas, &explain_cache] {
            fs::create_dir_all(dir).with_context(|| format!("创建目录失败: {}", dir.display()))?;
        }
        Ok(Self {
            config: root.join("config.json"),
            root,
            articles,
            seed,
            schemas,
            explain_cache,
        })
    }
}

/// 打字区 (文章与录入框) 的字号档位：设置页「打字」里的下拉菜单。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontTier {
    /// 小 (默认)：对应 `text_sm()`。
    #[default]
    Small,
    /// 标准：对应 `text_base()`。
    Base,
    /// 较大：对应 `text_lg()`。
    Large,
    /// 大：对应 `text_xl()`。
    ExtraLarge,
}

impl FontTier {
    pub fn all() -> [FontTier; 4] {
        [
            FontTier::Small,
            FontTier::Base,
            FontTier::Large,
            FontTier::ExtraLarge,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            FontTier::Small => "小",
            FontTier::Base => "标准",
            FontTier::Large => "较大",
            FontTier::ExtraLarge => "大",
        }
    }

    /// 实际字号 (逻辑像素)。与 gpui-component 的 text_sm / text_base / text_lg /
    /// text_xl 一一对应，文章区与录入框共用这一个值。
    pub fn px(self) -> f32 {
        match self {
            FontTier::Small => 14.0,
            FontTier::Base => 16.0,
            FontTier::Large => 18.0,
            FontTier::ExtraLarge => 20.0,
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::all().into_iter().find(|tier| tier.label() == label)
    }
}

/// OpenAI 兼容接口的一份配置 (设置页「AI 配置」里的一条)。
///
/// 每个字段都带 `default`：旧版本或手工改坏的配置缺一个 `api_key` 时只让这个字段
/// 为空，不至于把整份配置 (连同别家的 Key) 一起判成解析失败。
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiProvider {
    pub name: String,
    pub base_url: String,
    pub api_key: String,
}

impl std::fmt::Debug for AiProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AiProvider")
            .field("name", &self.name)
            .field("base_url", &self.base_url)
            .field("api_key", &"[已隐藏]")
            .finish()
    }
}

/// 模型缓存的键：接口地址 + API Key。
///
/// 只用配置名做键会在「同名配置换了地址或 Key」时继续用旧名单，所以缓存跟着这两个走。
pub type AiCacheKey = (String, String);

impl AiProvider {
    /// 这份配置的模型缓存键。地址与 Key 都去掉首尾空白，避免同一份配置两种写法。
    pub fn cache_key(&self) -> AiCacheKey {
        (
            self.base_url.trim().to_string(),
            self.api_key.trim().to_string(),
        )
    }

    /// 拼接 chat/completions 端点，兼容用户填写带或不带 `/v1` 的根地址。
    pub fn chat_endpoint(&self) -> String {
        let base = self.base_url.trim().trim_end_matches('/');
        if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        }
    }

    pub fn models_endpoint(&self) -> String {
        let base = self.base_url.trim().trim_end_matches('/');
        let base = base.strip_suffix("/chat/completions").unwrap_or(base);
        format!("{base}/models")
    }
}

/// 生成文章的覆盖要求。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverageMode {
    Exact,
    #[default]
    Preferred,
    Loose,
}

impl CoverageMode {
    pub fn all() -> [CoverageMode; 3] {
        [
            CoverageMode::Exact,
            CoverageMode::Preferred,
            CoverageMode::Loose,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            CoverageMode::Exact => "完全",
            CoverageMode::Preferred => "尽可能",
            CoverageMode::Loose => "宽松",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::all().into_iter().find(|m| m.label() == label)
    }

    /// 提示词里对覆盖程度的说明。
    pub fn instruction(self) -> &'static str {
        match self {
            CoverageMode::Exact => {
                "必须用上目标字词里的每一个字词，一个都不能少，为此可以牺牲句子的自然度。"
            }
            CoverageMode::Preferred => {
                "要尽量用上目标字词里的每一项，实在放不进去的可以放弃少数几项。"
            }
            CoverageMode::Loose => "可以用多少用多少，优先保证文章通顺、有意义。",
        }
    }
}

/// 思考强度：发给接口的 `reasoning_effort` 或显式关闭思考模式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    Off,
    #[default]
    Default,
    Low,
    Medium,
    High,
}

impl ReasoningEffort {
    pub fn all() -> [ReasoningEffort; 5] {
        [
            ReasoningEffort::Off,
            ReasoningEffort::Default,
            ReasoningEffort::Low,
            ReasoningEffort::Medium,
            ReasoningEffort::High,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            ReasoningEffort::Off => "关闭",
            ReasoningEffort::Default => "默认",
            ReasoningEffort::Low => "低",
            ReasoningEffort::Medium => "中",
            ReasoningEffort::High => "高",
        }
    }

    pub fn value(self) -> Option<&'static str> {
        match self {
            ReasoningEffort::Off | ReasoningEffort::Default => None,
            ReasoningEffort::Low => Some("low"),
            ReasoningEffort::Medium => Some("medium"),
            ReasoningEffort::High => Some("high"),
        }
    }

    pub fn thinking_off(self) -> bool {
        matches!(self, ReasoningEffort::Off)
    }

    pub fn from_label(label: &str) -> Option<Self> {
        Self::all().into_iter().find(|e| e.label() == label)
    }
}

/// 「自动空格」：目标里的空白位置要不要由程序代打。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoSpaceMode {
    /// 关闭 (默认)：空白照旧自己打。
    #[default]
    Off,
    /// 总是开启：不论文章字词是哪种顺序，空白都由程序完成。
    Always,
    /// 仅分词乱序时开启：分词后的练习文本满篇是分隔空格，只有这一档值得代打。
    WordsOnly,
}

impl AutoSpaceMode {
    pub fn all() -> [AutoSpaceMode; 3] {
        [
            AutoSpaceMode::Off,
            AutoSpaceMode::Always,
            AutoSpaceMode::WordsOnly,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            AutoSpaceMode::Off => "关闭",
            AutoSpaceMode::Always => "总是开启",
            AutoSpaceMode::WordsOnly => "仅分词乱序时开启",
        }
    }

    /// 在这轮的文章字词下，空白到底要不要代打。
    pub fn enabled(self, order: OrderMode) -> bool {
        match self {
            AutoSpaceMode::Off => false,
            AutoSpaceMode::Always => true,
            AutoSpaceMode::WordsOnly => order == OrderMode::Words,
        }
    }
}

/// 「录入区高度」：默认随窗口取固定比例，或自定义拖动并记住高度。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputHeightMode {
    /// 默认：按窗口高度取固定比例，分隔条不可拖动。
    #[default]
    Default,
    /// 自定义：拖动分隔条调整高度，松手后落盘。
    Custom,
}

impl InputHeightMode {
    pub fn all() -> [InputHeightMode; 2] {
        [InputHeightMode::Default, InputHeightMode::Custom]
    }

    pub fn label(self) -> &'static str {
        match self {
            InputHeightMode::Default => "默认",
            InputHeightMode::Custom => "自定义",
        }
    }
}

/// 「当前字词显示」：反色高亮，或只给当前字词加一条下划线。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CurrentWordStyle {
    /// 高亮 (默认)：主题色底 + 反色的字，与刚载入时一致。
    #[default]
    Highlight,
    /// 下划线：文字与未打到的字同色，下方加一条同色的线。
    Underline,
}

impl CurrentWordStyle {
    pub fn all() -> [CurrentWordStyle; 2] {
        [CurrentWordStyle::Highlight, CurrentWordStyle::Underline]
    }

    pub fn label(self) -> &'static str {
        match self {
            CurrentWordStyle::Highlight => "高亮",
            CurrentWordStyle::Underline => "下划线",
        }
    }
}

/// 默认提示词：可在「设置 → 提示词」里修改，文章页的提示词框只是临时覆盖。
pub const DEFAULT_PROMPT: &str = "请围绕「{{主题}}」写一篇用于中文打字练习的短文。\n必须用上这些目标字词：{{目标字词}}\n覆盖要求：{{覆盖要求}}\n要求句子通顺、有实际意义，不要堆砌字词。只输出正文，不要标题或解释。";

// 单次 `Config::load` 里回落过默认值的字段，由 `tolerant_field_value` 记录。
// 用线程局部而不是全局：`Config::load` 只在启动线程跑一次，测试又是每个用例
// 一个线程，串不到别的用例里去。
thread_local! {
    static FIELD_WARNINGS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn take_field_warnings() -> Vec<String> {
    FIELD_WARNINGS.with(|slot| std::mem::take(&mut *slot.borrow_mut()))
}

/// 字段级容错：先整段读成 `Value`，再转成目标类型；值非法时回落默认值。
///
/// 直接让 `serde` 在字段上报错会整份失败，下一次 `save` 就用默认值覆盖掉全部
/// AI Key 与码表路径。读成 `Value` 还有个好处：解析器一定把这段值完整吃掉，
/// 回落默认值之后还能继续读后面的字段。
fn tolerant_field_value<T>(value: serde_json::Value, field: &str) -> T
where
    T: serde::de::DeserializeOwned + Default,
{
    match <T as Deserialize>::deserialize(value) {
        Ok(parsed) => parsed,
        Err(error) => {
            let message = format!("{field} 的值非法，已回落默认值 ({error})");
            crate::applog::write(&format!("[警告] config.json 的 {message}"));
            FIELD_WARNINGS.with(|slot| slot.borrow_mut().push(format!("{field} ({error})")));
            T::default()
        }
    }
}

/// 给一个字段生成带字段名的容错反序列化函数 (字段名只用于日志与提示)。
macro_rules! tolerant_field {
    ($fn_name:ident, $ty:ty, $field:literal) => {
        fn $fn_name<'de, D>(deserializer: D) -> std::result::Result<$ty, D::Error>
        where
            D: serde::Deserializer<'de>,
        {
            let value = <serde_json::Value as Deserialize>::deserialize(deserializer)?;
            Ok(tolerant_field_value::<$ty>(value, $field))
        }
    };
}

tolerant_field!(de_font_tier, FontTier, "ui.font_tier");
tolerant_field!(de_order_mode, OrderMode, "ui.order_mode");
tolerant_field!(de_hint_mode, HintMode, "ui.hint_mode");
tolerant_field!(de_current_word, CurrentWordStyle, "ui.current_word");
tolerant_field!(de_auto_space, AutoSpaceMode, "ui.auto_space");
tolerant_field!(
    de_input_height_mode,
    InputHeightMode,
    "ui.input_height_mode"
);
tolerant_field!(de_coverage, CoverageMode, "ui.coverage");
tolerant_field!(de_effort, ReasoningEffort, "ui.effort");

/// 界面外观配置。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// 打字区字号档位 (文章区与录入框同步)。
    #[serde(deserialize_with = "de_font_tier")]
    pub font_tier: FontTier,
    /// 练习文本的字符 / 词序：正常顺序、简单乱序、分词乱序。
    #[serde(deserialize_with = "de_order_mode")]
    pub order_mode: OrderMode,
    /// 高亮字词的粒度：最短匹配 (单字) 或最长匹配 (按码表取词)。
    #[serde(deserialize_with = "de_hint_mode")]
    pub hint_mode: HintMode,
    /// 当前字词的显示方式：反色高亮或下划线。
    #[serde(deserialize_with = "de_current_word")]
    pub current_word: CurrentWordStyle,
    /// 自动空格：目标里的空白要不要由程序完成。
    #[serde(deserialize_with = "de_auto_space")]
    pub auto_space: AutoSpaceMode,
    /// 录入区高度：默认随窗口，或自定义拖动。
    #[serde(deserialize_with = "de_input_height_mode")]
    pub input_height_mode: InputHeightMode,
    /// 自定义模式记住的录入区高度 (逻辑像素)；默认模式忽略。
    pub input_height: f32,
    /// 打字页左栏是否显示。
    pub show_left_panel: bool,
    /// 打字页右栏是否显示。
    pub show_right_panel: bool,
    /// 「AI 生成」里上次选中的配置名与模型。
    pub ai_provider: String,
    pub ai_model: String,
    pub ai_manual_model: bool,
    /// 「设置 → 提示词」里的默认提示词；文章页的提示词框只是本次运行的临时覆盖。
    pub default_prompt: String,
    #[serde(deserialize_with = "de_coverage")]
    pub coverage: CoverageMode,
    #[serde(deserialize_with = "de_effort")]
    pub effort: ReasoningEffort,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            font_tier: FontTier::default(),
            order_mode: OrderMode::default(),
            hint_mode: HintMode::default(),
            current_word: CurrentWordStyle::default(),
            auto_space: AutoSpaceMode::default(),
            input_height_mode: InputHeightMode::default(),
            input_height: 0.0,
            show_left_panel: true,
            show_right_panel: true,
            ai_provider: String::new(),
            ai_model: "deepseek-chat".into(),
            ai_manual_model: false,
            default_prompt: DEFAULT_PROMPT.into(),
            coverage: CoverageMode::default(),
            effort: ReasoningEffort::default(),
        }
    }
}

/// 配置里的码表路径处于哪种状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DictPathState {
    /// 配置了，且文件存在。
    Configured(PathBuf),
    /// 配置了，但文件现在不在：改名、拔了移动硬盘或网络盘离线都算。
    Missing(PathBuf),
    /// 从没配置过，可以自动探测小狼毫的设定。
    Unset,
}

/// 全部持久化配置。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub dict_path: String,
    pub ui: UiConfig,
    pub ai: Vec<AiProvider>,
    /// 上次打开的文章 id。
    pub last_article: String,
}

/// [`Config::load`] 的结果：配置本身、启动时要提示的警告，以及本次运行能否写盘。
///
/// 读失败 (权限、文件被占用等) 与「没有配置文件」是两回事：前者必须以只读方式运行，
/// 否则任何一次 `save` 都会把「默认值 + 本次改动」整份覆盖用户原配置。
pub struct ConfigLoad {
    pub config: Config,
    /// 启动后在状态栏显示的警告；`None` 表示一切正常。
    pub warning: Option<String>,
    /// 读取配置文件失败 (文件存在但读不出来)：本次运行禁止写配置。
    pub read_only: bool,
}

impl Config {
    pub fn load(paths: &Paths) -> ConfigLoad {
        let text = match fs::read_to_string(&paths.config) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return ConfigLoad {
                    config: Self::default(),
                    warning: None,
                    read_only: false,
                };
            }
            Err(error) => {
                // 权限不足、被同步工具或杀软占用、路径指向目录等：原配置可能完好但读不出来。
                // 此时绝不能写盘 —— 见 [`ConfigLoad::read_only`]。
                let message = format!(
                    "读取 {} 失败：{error}；本次运行不会保存配置，以免用默认值覆盖原文件",
                    paths.config.display()
                );
                return ConfigLoad {
                    config: Self::default(),
                    warning: Some(message),
                    read_only: true,
                };
            }
        };
        // 上一轮 (或同一次重试) 留下的字段告警不能串到下一条配置上。
        take_field_warnings();
        let parsed = serde_json::from_str::<Self>(&text);
        let field_warnings = take_field_warnings();
        match parsed {
            Ok(config) => {
                let warning = (!field_warnings.is_empty()).then(|| {
                    format!(
                        "config.json 有字段值非法，已回落默认值：{}",
                        field_warnings.join("；")
                    )
                });
                ConfigLoad {
                    config,
                    warning,
                    read_only: false,
                }
            }
            Err(error) => {
                let message = match backup_config(&paths.config) {
                    Ok(bak) => format!(
                        "config.json 解析失败 ({error})，本次按默认配置运行；原文件已备份到 {}",
                        bak.display()
                    ),
                    Err(copy_error) => format!(
                        "config.json 解析失败 ({error})，本次按默认运行；备份原文件也失败：{copy_error}"
                    ),
                };
                ConfigLoad {
                    config: Self::default(),
                    warning: Some(message),
                    read_only: false,
                }
            }
        }
    }

    pub fn save(&self, paths: &Paths) -> Result<()> {
        fs::create_dir_all(&paths.root)
            .with_context(|| format!("创建配置目录失败: {}", paths.root.display()))?;
        let text = serde_json::to_string_pretty(self)?;
        crate::fsutil::write_atomic(&paths.config, &text)
            .with_context(|| format!("写入配置失败: {}", paths.config.display()))?;
        Ok(())
    }

    /// 当前配置指向的码表路径处于哪种状态。
    ///
    /// 「从没配置」与「配置了但文件不在」要分开：前者可以自动探测小狼毫的设定，
    /// 后者必须报错并保留原路径，不能拿猜到的路径把用户的选择覆盖掉。
    pub fn dict_path_state(&self) -> DictPathState {
        let configured = self.dict_path.trim();
        if configured.is_empty() {
            return DictPathState::Unset;
        }
        let path = PathBuf::from(configured);
        if path.is_file() {
            DictPathState::Configured(path)
        } else {
            DictPathState::Missing(path)
        }
    }

    pub fn guess_dict_path() -> Option<PathBuf> {
        let rime = dirs::data_dir()?.join("Rime");
        Self::dict_path_from_rime(&rime).or_else(|| crate::rime::schema::largest_dict_in_dir(&rime))
    }

    fn dict_path_from_rime(rime: &Path) -> Option<PathBuf> {
        let custom = crate::rime::schema::read_text(&rime.join("default.custom.yaml"))?;
        let name = crate::rime::schema::first_schema_id(&custom)?;
        crate::rime::schema::dict_path_for_schema(&rime.join(format!("{name}.schema.yaml")))
    }

    /// 按名字找一份 AI 配置。
    pub fn ai_provider(&self, name: &str) -> Option<&AiProvider> {
        self.ai.iter().find(|provider| provider.name == name)
    }

    /// 新增或更新一份 AI 配置。
    pub fn upsert_ai(&mut self, provider: AiProvider) -> bool {
        match self.ai.iter_mut().find(|p| p.name == provider.name) {
            Some(slot) => {
                let changed =
                    slot.base_url != provider.base_url || slot.api_key != provider.api_key;
                *slot = provider;
                changed
            }
            None => {
                self.ai.push(provider);
                true
            }
        }
    }
}

/// 解析失败时保留几份配置备份。
const CONFIG_BACKUP_KEEP: usize = 5;

/// 解析失败时的配置备份：`config.json.20261025-195700.bak`。
///
/// 名字带时间戳，第二次失败不会把上一次的备份冲掉；同一秒内连续失败再加序号。
fn backup_config(path: &Path) -> std::io::Result<PathBuf> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config.json".into());
    let mut backup = path.with_file_name(format!("{file_name}.{stamp}.bak"));
    let mut index = 1;
    while backup.exists() {
        backup = path.with_file_name(format!("{file_name}.{stamp}-{index}.bak"));
        index += 1;
    }
    fs::copy(path, &backup)?;
    prune_config_backups(path);
    Ok(backup)
}

/// 只保留最近 [`CONFIG_BACKUP_KEEP`] 份；文件名带时间戳，字典序就是时间序。
fn prune_config_backups(path: &Path) {
    let (Some(dir), Some(file_name)) = (path.parent(), path.file_name()) else {
        return;
    };
    if dir.as_os_str().is_empty() {
        return;
    }
    let prefix = format!("{}.", file_name.to_string_lossy());
    let mut backups: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|candidate| {
            candidate.file_name().is_some_and(|name| {
                let name = name.to_string_lossy();
                name.starts_with(&prefix) && name.ends_with(".bak")
            })
        })
        .collect();
    backups.sort();
    let keep_from = backups.len().saturating_sub(CONFIG_BACKUP_KEEP);
    for old in &backups[..keep_from] {
        let _ = fs::remove_file(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_paths(name: &str) -> Paths {
        let root = std::env::temp_dir().join(format!(
            "intelligent-typer-2-config-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        Paths {
            config: root.join("config.json"),
            articles: root.join("articles"),
            seed: root.join("seed"),
            schemas: root.join("schemas"),
            explain_cache: root.join("explain-cache"),
            root,
        }
    }

    /// 这一份配置留下的全部备份，按文件名排序 (也就是时间顺序)。
    fn config_backups(paths: &Paths) -> Vec<PathBuf> {
        let mut backups: Vec<PathBuf> = fs::read_dir(&paths.root)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name().is_some_and(|name| {
                    let name = name.to_string_lossy();
                    name.starts_with("config.json.") && name.ends_with(".bak")
                })
            })
            .collect();
        backups.sort();
        backups
    }

    #[test]
    fn missing_config_loads_defaults_and_stays_writable() {
        let paths = temp_paths("missing");
        let loaded = Config::load(&paths);
        assert!(loaded.warning.is_none(), "没有配置不是错误");
        assert!(!loaded.read_only, "首次运行必须能正常写配置");
        assert_eq!(loaded.config.ui.font_tier, FontTier::default());
        assert_eq!(loaded.config.ui.ai_model, "deepseek-chat");
    }

    #[test]
    fn valid_config_roundtrips_through_disk() {
        let paths = temp_paths("roundtrip");
        let mut config = Config {
            dict_path: "C:\\Rime\\wubi.dict.yaml".into(),
            last_article: "article-1".into(),
            ..Config::default()
        };
        config.ui.font_tier = FontTier::Large;
        config.ui.show_left_panel = false;
        config.ai.push(AiProvider {
            name: "本地".into(),
            base_url: "http://127.0.0.1:8080/v1".into(),
            api_key: "key".into(),
        });
        config.save(&paths).unwrap();

        let loaded = Config::load(&paths);
        assert!(loaded.warning.is_none());
        assert!(!loaded.read_only);
        assert_eq!(loaded.config.dict_path, config.dict_path);
        assert_eq!(loaded.config.ui.font_tier, FontTier::Large);
        assert!(!loaded.config.ui.show_left_panel);
        assert_eq!(loaded.config.last_article, "article-1");
        assert_eq!(loaded.config.ai.len(), 1);
        assert_eq!(loaded.config.ai[0].name, "本地");
    }

    /// 解析失败照旧备份原文件，并且仍然允许写盘 (备份已经是退路)。
    #[test]
    fn broken_config_is_backed_up_and_still_writable() {
        let paths = temp_paths("broken");
        fs::write(&paths.config, "{ 不是 JSON").unwrap();
        let loaded = Config::load(&paths);
        assert!(!loaded.read_only, "解析失败已备份，允许随后写入正常配置");
        let warning = loaded.warning.expect("解析失败要给提示");
        assert!(warning.contains("解析失败"), "{warning}");
        assert!(warning.contains("已备份"), "{warning}");

        let backups = config_backups(&paths);
        assert_eq!(backups.len(), 1, "解析失败要留一份带时间戳的备份");
        assert_eq!(fs::read_to_string(&backups[0]).unwrap(), "{ 不是 JSON");
    }

    /// 第二次解析失败不能把上一次的备份冲掉：文件名带时间戳，各留各的。
    #[test]
    fn repeated_failures_keep_every_backup() {
        let paths = temp_paths("broken-twice");
        fs::write(&paths.config, "{ 第一次").unwrap();
        Config::load(&paths);
        fs::write(&paths.config, "{ 第二次").unwrap();
        Config::load(&paths);

        let backups = config_backups(&paths);
        assert_eq!(backups.len(), 2, "{backups:?}");
        let contents: Vec<String> = backups
            .iter()
            .map(|path| fs::read_to_string(path).unwrap())
            .collect();
        assert!(
            contents.iter().any(|text| text == "{ 第一次"),
            "{contents:?}"
        );
        assert!(
            contents.iter().any(|text| text == "{ 第二次"),
            "{contents:?}"
        );
    }

    /// 备份只保留最近 [`CONFIG_BACKUP_KEEP`] 份，老的不无限堆积。
    #[test]
    fn old_backups_are_pruned() {
        let paths = temp_paths("broken-prune");
        for index in 0..(CONFIG_BACKUP_KEEP + 2) {
            fs::write(
                paths
                    .root
                    .join(format!("config.json.2020010{index}-000000.bak")),
                format!("旧备份 {index}"),
            )
            .unwrap();
        }
        fs::write(&paths.config, "{ 坏配置").unwrap();
        Config::load(&paths);
        assert_eq!(config_backups(&paths).len(), CONFIG_BACKUP_KEEP);
    }

    /// 单个枚举字段的值非法时只回落该字段，别的字段照旧读入，也不整份作废。
    #[test]
    fn invalid_enum_fields_fall_back_and_keep_the_rest() {
        let paths = temp_paths("enum-fallback");
        fs::write(
            &paths.config,
            r#"{
                "dict_path": "C:\\Rime\\wubi.dict.yaml",
                "ui": {
                    "font_tier": "huge",
                    "order_mode": "words",
                    "current_word": "rainbow",
                    "input_height": 240.0,
                    "show_left_panel": false
                },
                "ai": [{"name": "本地", "base_url": "http://127.0.0.1:8080/v1", "api_key": "k"}]
            }"#,
        )
        .unwrap();

        let loaded = Config::load(&paths);
        assert!(!loaded.read_only);
        assert_eq!(
            loaded.config.ui.font_tier,
            FontTier::default(),
            "非法值回落默认"
        );
        assert_eq!(
            loaded.config.ui.order_mode,
            OrderMode::Words,
            "合法字段照旧读入"
        );
        assert_eq!(loaded.config.ui.current_word, CurrentWordStyle::default());
        assert_eq!(loaded.config.ui.input_height, 240.0);
        assert!(!loaded.config.ui.show_left_panel);
        assert_eq!(loaded.config.dict_path, "C:\\Rime\\wubi.dict.yaml");
        assert_eq!(loaded.config.ai.len(), 1);
        assert_eq!(loaded.config.ai[0].api_key, "k");
        let warning = loaded.warning.expect("回落要告诉用户");
        assert!(warning.contains("ui.font_tier"), "{warning}");
        assert!(warning.contains("ui.current_word"), "{warning}");
        assert!(config_backups(&paths).is_empty(), "字段级容错不是整份失败");
    }

    /// 缺一个 `api_key` 只让那一份配置的 Key 为空，不拖垮整份配置。
    #[test]
    fn missing_ai_key_does_not_break_the_whole_config() {
        let paths = temp_paths("ai-missing-key");
        fs::write(
            &paths.config,
            r#"{
                "dict_path": "C:\\Rime\\wubi.dict.yaml",
                "ai": [
                    {"name": "本地", "base_url": "http://127.0.0.1:8080/v1"},
                    {"name": "云端", "base_url": "https://api.example.com", "api_key": "keep-me"}
                ]
            }"#,
        )
        .unwrap();

        let loaded = Config::load(&paths);
        assert!(loaded.warning.is_none(), "缺字段有默认值，不算错误");
        assert_eq!(loaded.config.dict_path, "C:\\Rime\\wubi.dict.yaml");
        assert_eq!(loaded.config.ai.len(), 2);
        assert_eq!(loaded.config.ai[0].api_key, "");
        assert_eq!(loaded.config.ai[0].name, "本地");
        assert_eq!(loaded.config.ai[1].api_key, "keep-me", "别家的 Key 不能丢");
    }

    /// 文件存在但读不出来 (这里用目录模拟)：必须只读运行，绝不写盘覆盖原文件。
    #[test]
    fn unreadable_config_runs_read_only() {
        let paths = temp_paths("unreadable");
        fs::create_dir_all(&paths.config).unwrap();
        let loaded = Config::load(&paths);
        assert!(loaded.read_only, "读失败必须禁止本次运行写配置");
        let warning = loaded.warning.expect("读失败要给提示");
        assert!(warning.contains("读取"), "{warning}");
        assert!(warning.contains("不会保存配置"), "{warning}");
        assert_eq!(loaded.config.ui.font_tier, FontTier::default());
    }

    #[test]
    fn font_tiers_map_to_text_sizes() {
        assert_eq!(FontTier::Small.px(), 14.0);
        assert_eq!(FontTier::Base.px(), 16.0);
        assert_eq!(FontTier::Large.px(), 18.0);
        assert_eq!(FontTier::ExtraLarge.px(), 20.0);
    }

    /// 打字页新增的三个下拉：默认值、文字与落盘字面量。
    #[test]
    fn typing_settings_default_to_plain_typing() {
        let ui = UiConfig::default();
        assert_eq!(ui.order_mode, OrderMode::Normal, "默认正常顺序");
        assert_eq!(ui.hint_mode, HintMode::Shortest, "默认最短匹配");
        assert_eq!(ui.auto_space, AutoSpaceMode::Off, "默认不自动空格");
        assert_eq!(
            ui.input_height_mode,
            InputHeightMode::Default,
            "默认按窗口取录入区高度"
        );
        assert_eq!(
            InputHeightMode::all().map(|mode| mode.label()),
            ["默认", "自定义"]
        );
    }

    /// 默认提示词随配置落盘；旧配置没有这个字段时回落到内置文案。
    #[test]
    fn default_prompt_is_persisted_and_backfilled() {
        assert_eq!(UiConfig::default().default_prompt, DEFAULT_PROMPT);

        let old: UiConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(old.default_prompt, DEFAULT_PROMPT, "旧配置缺字段时补默认值");

        let custom: UiConfig =
            serde_json::from_str(r#"{"default_prompt":"自定义提示词"}"#).unwrap();
        assert_eq!(custom.default_prompt, "自定义提示词");
    }

    #[test]
    fn auto_space_modes_map_to_their_menu_labels() {
        assert_eq!(
            AutoSpaceMode::all().map(|mode| mode.label()),
            ["关闭", "总是开启", "仅分词乱序时开启"]
        );
        assert_eq!(
            serde_json::to_string(&AutoSpaceMode::WordsOnly).unwrap(),
            "\"words_only\""
        );
    }

    /// 「仅分词乱序时开启」只在分词乱序那一档生效，其余两档照旧自己打空格。
    #[test]
    fn auto_space_words_only_follows_the_order_mode() {
        let mode = AutoSpaceMode::WordsOnly;
        assert!(!mode.enabled(OrderMode::Normal));
        assert!(!mode.enabled(OrderMode::Chars));
        assert!(mode.enabled(OrderMode::Words));

        assert!(!AutoSpaceMode::Off.enabled(OrderMode::Words));
        assert!(AutoSpaceMode::Always.enabled(OrderMode::Normal));
        assert!(AutoSpaceMode::Always.enabled(OrderMode::Words));
    }

    /// 「当前字词显示」：默认高亮、两个选项的标签与落盘字面量，旧配置缺字段回落默认。
    #[test]
    fn current_word_style_defaults_to_highlight_and_roundtrips() {
        assert_eq!(
            UiConfig::default().current_word,
            CurrentWordStyle::Highlight
        );
        assert_eq!(
            CurrentWordStyle::all().map(|style| style.label()),
            ["高亮", "下划线"]
        );
        assert_eq!(
            serde_json::to_string(&CurrentWordStyle::Underline).unwrap(),
            "\"underline\""
        );
        let old: UiConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(
            old.current_word,
            CurrentWordStyle::Highlight,
            "旧配置缺字段时补默认值"
        );
    }

    #[test]
    fn hint_modes_map_to_their_menu_labels() {
        assert_eq!(
            HintMode::all().map(|mode| mode.label()),
            ["最短匹配", "最长匹配"]
        );
    }

    #[test]
    fn chat_endpoint_is_normalised() {
        let provider = AiProvider {
            name: "x".into(),
            base_url: "https://api.deepseek.com/".into(),
            api_key: String::new(),
        };
        assert_eq!(
            provider.chat_endpoint(),
            "https://api.deepseek.com/chat/completions"
        );
        assert_eq!(
            provider.models_endpoint(),
            "https://api.deepseek.com/models"
        );
    }

    /// 从没配置、配置了且存在、配置了但不存在，三种状态要分得清。
    #[test]
    fn dict_path_state_distinguishes_unset_from_missing() {
        let dir = std::env::temp_dir().join(format!(
            "intelligent-typer-2-dict-state-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("test.dict.yaml");
        fs::write(&file, "---\nname: test\n...\n").unwrap();

        let mut config = Config::default();
        assert_eq!(config.dict_path_state(), DictPathState::Unset);

        config.dict_path = native_path(&file);
        assert_eq!(
            config.dict_path_state(),
            DictPathState::Configured(file.clone())
        );

        let missing = dir.join("gone.dict.yaml");
        config.dict_path = native_path(&missing);
        assert_eq!(config.dict_path_state(), DictPathState::Missing(missing));
    }

    #[test]
    fn native_path_uses_windows_separator() {
        let path = Path::new("a").join("b");
        assert_eq!(native_path(&path), "a\\b");
    }
}
