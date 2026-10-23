# 待办：代码与工程质量审核

> 审核范围：`src/` 全部 38 个 Rust 源文件（约 1.6 万行）、`utils/` 四个 PowerShell 脚本与 `build.rs`、`Cargo.toml`、`README.md`、`THIRD_PARTY_NOTICES.md`、仓库卫生。
> 审核基线：`cargo test` 178 通过 / 4 忽略（忽略项需本机 Rime 码表，属正常设计），`cargo check --all-targets` 零告警。
> 总体评价：**高于平均**。原子写盘、zip 路径穿越防护、Windows unsafe 布局钉测试、版本单一来源闭环、脚本错误处理与安全（无 `Invoke-Expression`）都做得扎实。下面按优先级列出仍需处理的点，每条带 `文件:行号`。

## 优先级 P1：数据安全与构建正确性

- [x] **配置读失败被当成「没有配置」，下一次保存会覆盖用户原配置** — `src/config.rs:392-394`
  `let Ok(text) = fs::read_to_string(...) else { return (Self::default(), None) }` 对**一切**读错误（权限、文件被杀软/同步工具占用）都静默回退默认值且不提示；全项目 22 处 `save_config` 任一改动都会把「默认值+本次改动」写盘覆盖真实配置。只有解析失败（`src/config.rs:397-407`）才备份 `config.json.bak`，读失败路径既无备份也无警告。应区分 `NotFound` 与其它 IO 错误，后者必须报错并禁止本次写盘。

- [x] **码表加载的序号防竞态只丢弃过期「结果」，不取消在途磁盘工作；连续触发会并发解压同一目录** — `src/app.rs:939-961`、`src/rime/mod.rs:88-92`
  `dict_token` 保证 UI 只认最后一次结果，但 `load_dict` 每次都新起 `run_background` 任务，两个在途任务会对同一 `schemas/<包名>` 执行 `remove_dir_all` + `extract_all`（`src/rime/archive.rs:171-193`），交错执行会互相删对方刚写的文件。应在发起新加载时取消/排队旧解压任务，或让解压目录按 token 命名。

- [x] **`read_dir` 失败静默返回空文章库，内存与磁盘状态分叉** — `src/article/mod.rs:219-221`
  `let Ok(entries) = fs::read_dir(&self.dir) else { return; }` 之后 `items` 为空且无提示。此时 `title_exists`/`get` 全部失真：「保存」同名文章会新建第二个 id（`make_id` 按时间戳生成），磁盘出现同名重复文件，20000 字导入、`update_best` 都作用在错误的库状态上。至少应置一个「文章库加载失败」的可见状态。

- [x] **`build.rs` 资源编译失败仅 warning，而 README 主构建路径完全绕开兜底自检** — `build.rs:36-40`、`README.md:22-32`
  `resource.compile()` 失败只 `cargo:warning` 不 fail 构建；README 教用户的主流程是裸 `cargo build --release` + 直接运行，不经过 `utils/build.ps1:87-115` 的 PE 头/版本自检。没有 MSVC `rc.exe` 的环境（如 GNU 工具链）会**静默**得到无图标、无版本资源的 exe。资源失败应改为构建失败，或 README 注明必须 MSVC 工具链并建议走 `utils\build.ps1`。

- [x] **`THIRD_PARTY_NOTICES.md` 对二进制分发的许可义务不完整** — `THIRD_PARTY_NOTICES.md:24-27`
  「完整清单见 `Cargo.lock`」不成立（`Cargo.lock` 不含许可信息）；exe 静态链接了整个 gpui 生态（Apache-2.0 系），Apache-2.0 §4 要求随二进制附**许可全文与 NOTICE**，当前只笼统写「均为 MIT 或 Apache-2.0」且只附了 MIT 全文。建议用 `cargo-about`/`cargo-deny` 生成完整清单，随 `LICENSE` 一起进 `dist`（`utils/build.ps1:78-85` 现只拷两个文件）。

## 优先级 P2：吞错误与可维护性

- [x] `src/article/mod.rs:431` — `install_seeds` 里 `let _ = self.save(article)` 吞掉内置文章写盘失败；磁盘只读/满时用户只看到空文章库。对比 `restore_seeds`（449-451）会统计成功数，口径不一致。至少写 `applog` 并提示。

- [x] `src/pages/articles.rs:1094-1095` — 批量生成用 `is_err()` 丢弃 anyhow 根本原因，只显示「写入《…》失败」，与其它路径 `format!("…：{error}")` 的口径不一致。应带上具体错误。

- [x] `src/app.rs:2207-2233` 与 `src/app.rs:1538-1570` — `export_article` 与 `export_editor` 约 30 行复制粘贴，且错误处理不一致：前者 `else { None }` 静默吞掉保存对话框的 `Ok(Err(_))`，后者会 `set_error`。应抽成 `export_text(content, suggested_name)` 统一行为。

- [x] `src/app.rs:242-691` — `AppView::new` 长达 450 行；`panels.rs:143`（`AiPanel::new` 173 行）、`panels.rs:518`（`SettingsPanel::new` 187 行）同类。无法单测、无法复用。建议按页面/面板拆构造函数。

- [x] `src/pages/settings.rs:403-405`（另见 `src/pages/typing.rs:209、490`）— 依赖「渲染中不能再 `view.read(cx)`」的隐式借用约定，靠 `let _ = cx` 规避 panic（`src/pages/settings.rs:57-63`、`src/pages/articles.rs:841-846` 注释直言会 panic）。易碎的重入约束，应把行数改为 delegate 内缓存（如 `ArticlesTable` 的做法）。

- [x] `src/article/mod.rs:279-281` — `migrate_seed_title` 的 `let _ = write_atomic(...)` 吞掉迁移写盘失败：内存已改名、磁盘未改，重启后重复迁移。应把错误传给调用方或写日志。

- [ ] `src/ai/mod.rs:172-220` + `src/pages/articles.rs:1189` — AI 请求无取消路径：每次尝试 180s 超时 × 最多 4 次 + 退避 sleep，全程 `ai.generating = true`，界面没有取消按钮，`_tasks`（`src/app.rs:872` 的 `retain`）也不回收未完成任务。网络异常时用户只能干等或杀进程。

- [x] 魔数散落，判定/布局阈值无常量、无出处：
  - `src/app.rs:1188` `2200.0 + 字数 * 260.0` — 「打得慢才算不熟字词」的判定阈值；
  - `src/pages/typing.rs:402` `(viewport_h * 0.34).clamp(150., 320.)` — 录入区默认高度比例与上下限；
  - `src/pages/typing.rs:424-425` `600.0` 上限与 `ARTICLE_MIN_HEIGHT` 混用，`120.` 在 459/465 重复；
  - `src/pages/articles.rs:965` `default_per = 500`、`src/pages/articles.rs:1082` `packed.len() > 200`、`src/ai/mod.rs:174` 重试退避 `800ms`。

- [x] 重复字面量与重复常量定义：
  - `src/panels.rs:580、600、620、640、667` 五处 `px(200.)`，158/177 两处 `px(220.)`，271/278 两处 `px(160.)` — 下拉宽度应提常量；
  - `src/pages/articles.rs:784` 硬编码了 `src/ui/layout.rs:66` 的 `TABLE_ROW_HEIGHT`（32）与边框 2，改行高会漏改；
  - `TABLE_MAX_HEIGHT` 同名不同值定义两次：`src/pages/articles.rs:30`（320.）与 `src/pages/settings.rs:28`（300.），应改名或统一。

- [x] `src/panels.rs:333-352` 与 `453-472`、`577-682` — 复制粘贴的控件构造：`QuickSettings::new` 与 `sync` 各写一遍相同的 5 组 `all().iter().position(...)`；`SettingsPanel::new` 里 5 个 `GradientSelect` 除标签外逐行相同。应提为 `index_of` 与 `enum_select`。

- [x] `utils/check.ps1:42` — `cargo clippy --all-targets` 不带 `-- -D warnings`，Clippy 警告不会让检查失败；三步都无 `--locked`，`Cargo.lock` 漂移不会被发现；不跑 `cargo build --release`，`build.rs` 的 winresource/版本资源不在检查覆盖内。建议 clippy 加 `-D warnings`、各步加 `--locked`。

## 优先级 P3：文档、依赖与细节

- [ ] `README.md:199` — 更新说明写了代码里不存在的功能「撤销导入」。全仓只有 `undo_delete`（`src/article/mod.rs:378`、`src/app.rs:1314`），正文 `README.md:91` 也只提「撤销删除」，changelog 自相矛盾。删掉或补实现。

- [ ] `Cargo.toml:23` — `gpui-kit-skeuomorph` 用短哈希 rev `7910fc3` 指向个人仓库：短 rev 理论上可歧义；仓库删除/force-push 会让所有新 clone 构建失败（`Cargo.lock` 虽锁全哈希，但依赖 GitHub 继续提供该对象）。建议改全哈希 rev、打 tag 或 vendoring；README 依赖说明也未提示构建需访问 GitHub 拉 git 依赖。

- [ ] `Cargo.toml:32` — `ureq` 关 default-features 后 TLS 只走 `webpki-roots`（内置 Mozilla 根），不走系统证书库。自签证书或企业 MITM 代理会握手失败，而 README 鼓励接「OpenAI 兼容接口」（含自建/内网服务）。FAQ（`README.md:170`）只讲 404 不讲证书；另注意关掉的 `charset` 特性意味着非 UTF-8 响应体不转码。建议 FAQ 补证书失败说明，或考虑可配置根证书。

- [ ] `utils/check.ps1:2` — 引用的 `TODO.md 的 R-1` 已不存在（TODO.md 曾在 `40f0caa`/`7cd6c07` 清理）；`utils/window_capture.py:9` 引用的 `同目录的 SKILL.md` 从未入库。两处失效引用应改掉（本文件重建后可改为指向对应条目）。

- [ ] `utils/build.ps1:48-65` — 用三条正则解析 `Cargo.toml` 取 exe 名与版本，脆弱（改 `version.workspace = true`、调段顺序、多行字符串都会取错值）。建议改用 `cargo metadata --no-deps --format-version 1`。

- [ ] `README.md:91` — 引号内 UI 文案与实际不符：README 写「原文 N 字，将保留 20000 字」，实际弹窗（`src/article/mod.rs:520-524`）是「《{}》原文 {} 字，超过上限 {} 字，继续导入只会保留前 {} 字」。既然加引号应逐字一致。

- [ ] `README.md:140` — 日志轮转描述不精确：实际只在**启动时**检查并轮转（`src/applog.rs:22-27`），`write()`（`src/applog.rs:37-55`）不看大小，单次长会话可超过 2MB 直到下次启动。另数据路径表漏了 `%APPDATA%\intelligent-typer-2\seed\`（`src/config.rs:40` 创建、`src/article/mod.rs:183-185` 写 `.seeded` 首启标记）。

- [ ] `README.md:5,154` — 版本写法 `v2.2` 与 `Cargo.toml:3` 的 `2.2.0` 不完全一致；更新说明 `README.md:180,207` 混用 `v2.2`/`v2.1`/`v2.0.1`/`v2`。建议统一 `v2.2.0`。

- [ ] `src/main.rs:99` — 启动路径 `expect("打开主窗口失败")`：release 是 `windows_subsystem = "windows"`，panic hook 只写日志，用户看不到任何界面就退出。建议弹系统错误框再退出。

- [ ] `src/cn_seg/hmm.rs:60` — LazyLock 初始化 `expect("prob_emit.json 解析失败")`：内嵌数据损坏时点「分词」直接 panic。可退化为「跳过 HMM」并提示。

- [ ] `src/applog.rs:46-50` — `let _ = OpenOptions…write_all` 吞掉日志写失败；日志是 release 下唯一诊断渠道，日志本身失败时应至少向 stderr/调试输出 fallback 一次。

- [ ] `src/platform.rs:567` — 文档引用不存在的 `window_handle_id`（stale doc）；实际 `src/pages/settings.rs:488` 传 `owner = 0`，文件对话框没有宿主 HWND，可能被主窗口挡住且不居中。

- [ ] `src/platform.rs:125-136、239-251` — 钩子回调里 `KEYS.lock()` 依赖「锁内不做消息泵」这一隐式约定防同线程重入死锁（`std::sync::Mutex` 不可重入）。当前持锁段确实安全，但前提没写进注释；重构（持锁时 `cx.notify`/`window.update`）会引入死锁。顺带 `record_key` 的 `pending` 无上限，可加防御。

- [ ] 平台耦合：非 Windows 无法编译，且 `cfg` 分支是死代码 — `src/platform.rs` 整个模块无 `#[cfg(windows)]`，`src/main.rs:26` 无条件 `mod platform;`，而 `src/config.rs:13-21` 又写了 `cfg(not(windows))` 的 `native_path`（永远编译不到）。要么用 `#[cfg(windows)]` + stub 真正做编译隔离，要么在 Cargo.toml/README 明确「仅 Windows target」并删掉死分支。

- [ ] `src/typing/engine.rs:166、271-278` — `error_units(&self)` 用 `RefCell` 做 memo：`borrow()` 与 `borrow_mut()` 紧邻使用，当前安全，但任何让 `compute_error_units` 链路再调 `error_units` 的改动都会运行时双重借用 panic，也让 `Session` 失去自动 `Send`。

- [ ] 导出写盘用 `std::fs::write` 直写（`src/app.rs:1549、2216`）而非项目口径的 `fsutil::write_atomic`。目标是用户自选路径、风险低，但与全项目原子写不一致（可留注释说明例外原因）。

- [ ] 测试覆盖缺口：`app.rs`(2637 行)、`panels.rs`、`pages/typing.rs`、`pages/settings.rs`、`theme.rs`、`icon_toggle.rs`、`ui/widgets.rs` 全部 0 测试；`Config::load/save` 的磁盘往返与「解析失败→备份」路径无测试（`src/config.rs:470-597` 只测了枚举标签与 serde 默认值）。核心纯逻辑覆盖很好（打字引擎 40、文章 34、码表 31、分词、AI 解析都有测试），缺的是配置 IO 与 UI 协调层——优先补 P1 里 config 读失败那条的测试。

- [ ] `build.rs:44` — doc 示例 `2.1.0` 已过时（现版本 2.2.0）；`build.rs:46-54` `version_words` 对预发布版本如 `2.2.0-beta.1` 会把 `1` 当第 4 段 build 号，版本资源语义错误（当前版本号规范下不触发）。

- [ ] `utils/drop.ps1:97-98` — 7-Zip 退出码 1（warning，非致命）也被当失败中止，偏严；`utils/install.ps1:33,41` 子脚本失败统一 `exit 1`，未沿用 `$LASTEXITCODE`，与 `utils/check.ps1:7` 的口径不一致；`utils/build.ps1:92-99` PE 解析硬编码 PE32+ 偏移，换 x86/ARM64 目标会误判（当前单目标可接受，注释已声明）。

- [ ] `utils/window_capture.py` — 开发辅助工具（Win32 `PrintWindow` 静默抓 GUI 截图），工程质量不错、保留合理，但 README 完全未提及（只介绍 build/drop/install/check 四个脚本，`README.md:36-56`）。建议 README 加一节「开发工具」或在文件头改掉失效的 SKILL.md 引用。
