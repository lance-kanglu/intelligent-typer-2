# TODO：项目质量审核

> 基线：`7cc1345`，`cargo test` 220 通过 / 4 忽略，`cargo clippy --all-targets --locked -- -D warnings`
> 与 `cargo fmt --check` 干净。门禁本身没有问题，本清单全是**测试与 Clippy 抓不到**的缺口。
> 范围：全仓质量审核 (UI 层 / 打字与分词核心 / 网络与存储 / 平台与工程化)，
> 结论已逐条对照源码核实过，路径拼接类问题另写过最小复现。
> 用法：完成一项勾一项；按「高 → 中 → 低」推进，高优先级里第 1、2 条先做。
> 说明：上一轮打字页调整的 TODO (7 项) 已全部完成并入库，按旧例由本文件顶替。

## 已确认的决定

- 第 1 条修好后，分词乱序的产物必须满足**字符多重集守恒** (只允许换序与空格分隔)，
  现有的「词/组一个不少」测试不够，要加一条按字符计数的守恒测试。
- 第 2、5 条都涉及「名字拼进路径」：抽一个共用的 `safe_name_component()`，
  载入磁盘数据与新生成数据走同一个校验，不要两套口径。
- 第 4 条**不改变**「解析失败可备份后按默认值运行」的既有设计 (见 `config.rs:452-477`
  与对应测试)，只补字段级容错与备份不被二次覆盖。

## 高优先级：正确性与安全

### 1. 分词乱序会静默丢字符

`src/article/mod.rs:886-927` 的 `split_on_punctuation` 只把一部分标点当分隔符
(`——`、`…`、`《》`、「」、`·`、`–` 等都不在表内)，它们会留在中文组里；
`src/article/scramble.rs:141-158` 的 `word_groups` 对长组走 `cn_seg::segment` 之后
用 `is_practice_word` 过滤，这些字符组成的 token 直接被丢掉，`shuffle_words`
(`scramble.rs:182-192`) 拼接时**永久消失**。含破折号/书名号的文章，练习文本与
字数统计都会变少。模块注释「分隔符不进结果」只覆盖表内标点，这批字符既不是
分隔符也没被保留，属于漏网。

- [x] 统一口径二选一：补全 `split_on_punctuation` 的分隔符集合 (含 `——`、`…`、
  `《》`、「」、`『』`、`〈〉`、`·`、`–`、`—` 等)，或让 `word_groups` 保留被
  `is_practice_word` 滤掉的 token 原样回插 (`unique_words` 仍可只取可打词)。
- [x] 加「字符多重集守恒」测试：任意含上述标点的样本，`shuffle_words` 输出的
  非空白字符计数与原文一致。
- [x] 验收：分词乱序下练含 `——` 与《书名》的段落，文章区字符一个不少。

### 2. Rime 码表/方案名可拼出码表目录之外的路径

`src/rime/dict.rs:77-85` 的 `import_tables` 只拒绝 `..` 与 `:`，`src/rime/schema.rs:90-99`
的 `translator.dictionary` 完全不校验；`dir.join(name)` 遇到以 `\`、`/` 开头的名字会
**整体替换目录部分** (已实测：`C:\data\dicts`.join(`\evil`) → `C:\evil`)，
`\\srv\share\x` 会拼出 UNC 路径 —— 随后 `is_file()` 一次探测就触发 SMB 认证，
把 NTLM 哈希交给远端。恶意码表/方案包 (含解压出来的 schema) 可借此读盘上任意
`*.dict.yaml` 或外联内网共享。

- [x] 新增 `fn safe_name_component(name: &str) -> Result<()>`：拒绝 `..`、`:`、
  控制字符，以及 `Path::components()` 含 RootDir/Prefix 的名字 (即前导 `\`、`/`)；
  `import_tables` 与 `dict_path_for_schema` 共用它。
- [x] join 之后再断言 `import_path.starts_with(dir)` (必要时 `canonicalize` 后比)，
  越界即 `bail!` 并写 `applog`。
- [x] 单测：`\evil`、`/evil`、`\\srv\share\x`、`..\x`、`a:b` 全部被拒，
  `cn_dicts/8105` 这类合法子目录照常通过。

### 3. AI「测试」回调会吞掉用户正在填写的新配置行

`src/app.rs:2551-2583` 的 `test_and_add_ai` 完成回调只判 `pending_ai.is_none()`：
测试在途时点「取消」再点「新增配置」开始填第二行，旧请求回来时判据成立，
会把**点击时的旧字段值** `commit_pending_ai` 进配置，并把新行 (`pending_ai = None`)
静默销毁；测试期间编辑字段也会被回滚。另 `save_pending_ai` (`app.rs:2533-2536`)
在 `testing_ai` 时静默 return，点「保存」毫无反馈。

- [x] 给 `PendingAi` 加会话 id (或比对三个字段)，回调结果只提交到同一行；
  对不上就丢弃结果并提示「测试结果已过期」。
- [x] `testing_ai` 期间「保存」「新增」按钮置灰或点击时状态栏提示「接口测试中」。
- [x] 单测/手工：测试在途时取消 → 新增 → 填第二行 → 等结果回来，第二行不丢、
  配置里不出现旧值。

### 4. 配置单字段解析失败 = 整份作废并覆盖落盘

`src/config.rs:430-478`：`serde_json::from_str` 一个字段不合法就整份回落默认值且
`read_only: false`，下一次 `save` 用默认值覆盖 `config.json` —— 全部 AI Key、
码表路径等一并丢失。`AiProvider` 的三个字段 (`config.rs:106-111`) 没有
`#[serde(default)]`，缺一个 `api_key` 就足以触发整份失败；`config.json.bak` 是
`fs::copy` 覆盖写，第二次失败会把上次的备份也冲掉。

- [x] 字段级容错：枚举值非法时回落默认 (自定义 `Deserialize` 或
  `serde(untagged)` 中间值)，`AiProvider` 字段补 `#[serde(default)]`；
  解析日志写清是哪个字段。
- [x] 备份文件名带时间戳 (`config.json.20261025-195700.bak`)，只保留最近 N 份。
- [x] 单测：非法枚举值回落默认且其余字段保留；缺 `api_key` 的 AI 配置不拖垮整份。

## 中优先级：健壮性与性能

### 5. 文章 id 未消毒直接拼路径

`src/article/mod.rs:338` (`save`)、`405-411` (`delete`)、`447-455` (`update_best`) 都是
`self.dir.join(format!("{id}.json"))`，而 id 来自磁盘 JSON 的 `id` 字段
(`reload` 只在为空时才用安全的 `file_stem`)。损坏或恶意的 JSON 写
`"id": "..\\..\\x"` 即可让写入/删除落到文章目录之外；`make_id` 的过滤只保护新建文章。

- [x] 与第 2 条共用 `safe_name_component()`：`reload` 载入时消毒 id，
  不合法就降级为 `file_stem` 并把该文件记进 `corrupt`；`save`/`delete`/`update_best` 入参再校验一次。
- [x] 单测：id 含 `..\`、`/`、`:` 的 JSON 被降级或拒收，`delete` 不会删到目录外。

### 6. 打字页每帧重算全文统计

`src/pages/typing.rs:117-203` (`composition_row`、`article_info_section`) 每次 render 调
`composition()` / `char_count_without_newlines()` / `word_count()` / `paragraph_count()`；
`src/article/chars.rs:38-46` 的 `level_of` 用 `LEVEL1.contains(ch)` 对 3500/3000 字的
字符串线性扫描，2 万字文章每帧是上千万次字节比较 + `paragraph_count` 每帧分配整篇
`lines()` Vec。计时中每 200ms 重绘、每打一个字都重绘，长文必掉帧。
`panels.rs:73-75` 已有 `EditorStats` 缓存并注明「不能每帧都算」，口径不一致。

- [x] 文章统计快照化：载入/编辑/切乱序时算一次 (标题、字符数、字词数、段数、成分)，
  render 只读缓存；照 `EditorStats` 的指纹失效方案写。
- [x] `level_of` 改区间表二分或位图 (3500 + 3000 字表可按 `char as u32` 排序后二分)。
- [x] 验收：2 万字文章打字页输入不掉帧，切文章后统计数字立即刷新。

### 7. 下划线模式每帧对全文重新排版

`src/pages/typing.rs:639-698` 的 `underline_segments` 每帧 `shape_text` 整篇文章
(全文 shaping + `wrap_boundaries` 遍历)，只为画当前词下面那条线；
`follow_article_scroll` 已有一套按 (text, font, width) 缓存的 `RowTable` (`shape_row_table`)
没被复用。

- [x] 复用/扩展 `typing.row_table`：文本、字号、宽度不变就不重排，下划线段从缓存行信息计算。
- [x] 验收：下划线模式下 2 万字文章滚动与输入不掉帧，线的位置与现状逐像素一致。

### 8. 配置每次按键/每 0.5px 拖拽都整份落盘

`src/app.rs:887-897` (模型输入)、`899-918` (设置页提示词)、`src/pages/typing.rs:462-480`
(拖拽分隔条) 都在 `InputEvent::Change`/resize 回调里同步 `save_config` ——
UI 线程上序列化 + `fsync` + rename，配合杀软实时扫描会输入卡顿，也产生大量磁盘写。

- [x] 统一防抖：内存即改即生效，落盘合并到「最后一次改动后 500ms~1s」或失焦时；
  拖拽期间只记内存、拖拽结束再存。
- [x] 验收：拖拽分隔条期间 config.json 的 mtime 不变，松手后才更新。

### 9. DOM 遍历全递归、无深度/节点上限

`src/online/dom.rs:40-73、146-170` 的 `find`/`collect_all`/`collect_text` 按树深递归，
html5ever 不限嵌套深度；上游是第三方站点且 TLS 走系统证书库 (有意放行企业 MITM 根证书)，
一份深层嵌套的响应体可造出百万级节点 + 远超后台线程 2MiB 栈的递归深度 ——
Windows 上直接 stack overflow abort，panic hook 都接不住。

- [x] 遍历改迭代 (显式栈) 或加深度 (如 64) 与节点数上限，超限直接报「页面结构异常」。
- [x] 字典页响应体上限从默认值压到 1~2 MB (`online.rs` 的读取处)。
- [x] 用一个深层嵌套的假页面回归：返回错误而不是崩溃。

### 10. 归档解压：先分配后检查 + 解压前整目录删除

`src/rime/archive.rs:73-83、119`：`extract_package` 先 `fs::read` 整个 zip 进内存
(GB 级包直接 OOM)，`read_zip` 把全部解压数据攒内存，`total > EXTRACT_LIMIT` 是
每条解压完才检查，单条可先分配 `EXTRACT_LIMIT` 量级内存；
`src/rime/mod.rs:86-91、105-126` 解压前 `remove_dir_all(dest)`，目录名由 zip 文件名
清洗而来 (`a+b.zip` 与 `a_b.zip` 同落 `schemas/a_b`)，同名目录会被整目录删掉，
两个实例同时导入还会互删。

- [x] 读包前 `metadata().len()` 拒绝超大输入；按中央目录声明大小做累计预算，
  超限在分配之前报错。
- [x] 解压到带随机后缀的临时目录再原子换名；复用前只清理由程序写下的清单文件。
- [x] `src/rime/archive.rs:231-239` 保留设备名判断补尾随空格/点的规整
  (`NUL `、`CON `、`a.` 实测可绕过或撞名)，段名带尾随空格/点直接拒绝。

### 11. 原子写的临时文件名固定，存在竞态

`src/fsutil.rs:44-53`：临时文件固定为 `.名字.tmp`。程序没有单实例保护，两个实例
同时写同一目标会在同一临时文件上交错 `write_all`，任一方 rename 都可能把混杂内容
装进 config.json/文章文件；外部进程也可预占该名字制造写失败。

- [x] 临时名带 PID + 随机数，或 `create_new(true)` 失败即换名重试。
- [x] 单测：并发写同一路径后文件仍是合法 JSON。

### 12. 目标字符过滤留下隐形字符，且无 NFC 归一

`src/typing/engine.rs:89-96` 的 `is_target_char` 只剔 Cc 控制字符，ZWSP (U+200B)、
软连字符 (U+00AD)、中段 BOM (U+FEFF)、方向标记等 Cf 隐形字符会进入目标流 ——
肉眼看不见也打不出，进度永远卡住；`sync_from_text` 两侧都是 char 逐个比对且无 NFC 归一，
文章与输入法给出的组合形式不同时 (`e`+U+0301 vs `é`) 从该点起全部误判。

- [x] 目标流与录入侧统一过滤 Cf/不可见字符 (同一函数)，并做 NFC 归一。
- [x] 单测：含 ZWSP、软连字符、组合字符的文章，进度与判定不卡死、不错位。

### 13. 字数口径不一致，注释失实

`src/article/mod.rs:96-101` 的 `char_count_without_newlines` 只剔 `\n|\r`，文档称
「与打字目标流的口径一致」，但 `target_stream` 剔的是全部控制字符 (含行内 `\t`) ——
含制表符的文章，打字页「字符数 (换行除外)」大于实际可打字符数，进度与字数对不上。

- [x] `char_count_without_newlines` 复用 `is_target_char` 过滤 (或统计 `target_stream` 长度)，
  修正文档注释。
- [x] 单测：含 `\t` 与控制字符的文章，字数与目标流长度一致。

### 14. AI 请求：永久性错误也重试，取消不终止

`src/ai/mod.rs:253-285`：DNS 失败、TLS 握手失败、连接被拒这类不会自愈的错误与 5xx
一样重试 4 次，单次 `timeout_global` 180s，最坏约 12 分钟才报错；
`generate_cancellable` 的取消只让 UI 立即返回，worker 线程仍把请求跑完 (结果丢弃)，
反复取消/重开会积压在途请求并持续扣费。

- [x] 按错误类别重试：只重试超时/连接中断/5xx/429，其余首错即报。
- [x] 取消时把分段超时压短或主动断开连接，让请求尽快终止。

### 15. 释义缓存无限增长，空结果永久负缓存

`src/online.rs:131-138` 一个查询一个 JSON 文件且永不清理 (内存侧 `OnlinePanel.cache`
同样只增不减)；404/查不到的 `Entry::default()` 永久缓存，上游后补词条永远显示
「未收录」，只能手动删文件恢复。另 `src/pages/typing.rs:863-892` 把
`OnlineStatus::Error` 也渲染成「暂无释义」，网络失败与真没有释义无法区分。

- [x] 缓存加条目数/总字节上限 (LRU)；空结果缓存带 TTL (如 7 天)；设置页加
  「清空释义缓存」。
- [x] 界面区分三态：`Loading` 显示「正在查询…」、`Error` 显示失败原因与重试、
  仅 Ready 空结果显示「暂无释义」。

## 低优先级：清理与可维护性

### 16. 分词反向消歧形同虚设

`src/cn_seg/disambiguation.rs:12-20` 把字符整体倒置后跑 `dag_segment`，词典里是正序词，
倒序串几乎匹配不到多字词，反向结果退化为单字、`score` 永远不优于正向 ——
每个中文块白跑一遍 DAG+DP；个别「赢」的情形还可能切出原文没有的词片段。

- [x] 二选一：删掉 disambiguation 省掉双倍开销 (与上游 rust-cn-seg 的差异写进注释)，
  或改按 `dict.is_word(&reversed(word))` 修正反向匹配，并补一条「反向能赢」的测试。

### 17. `drop.ps1` 递归删除的路径围栏可绕过

`utils/drop.ps1:82-86、121`：`$TargetDir = Join-Path $DesktopDir $ProjectName` 只做字符串
`StartsWith` 校验，`$ProjectName` 取自 dist 里的 exe 名，`..exe` 之类可让
`"$DesktopDir\.."` 仍以桌面路径开头、校验通过，`Remove-Item -Recurse -Force` 删到桌面之外。

- [x] `[IO.Path]::GetFullPath` 归一化后要求目标父目录等于桌面目录，且 `$ProjectName`
  不含分隔符/点段，否则拒绝执行。

### 18. `window_capture.py` GDI 句柄泄漏

`utils/window_capture.py:163-186`：`GetWindowDC`/`CreateCompatibleDC` 成功后、
`CreateDIBSection` 失败 raise 时在 `try/finally` 之外，句柄不会释放；`GetWindowDC`
返回 NULL 也未检查。

- [x] DIB 创建挪进 try/finally，raise 前补 `DeleteDC`/`ReleaseDC`；`hdc` 为空即报错。

### 19. 键盘钩子被系统摘除后不重装；Alt 不计入组合键

`src/platform.rs:216-264`：WH_KEYBOARD_LL 回调超时会被 Windows 无声摘除，
`self.hook` 仍是 `Some`，`install()` 早退、`take()` 永远返回空，击键统计静默归零；
`UnhookWindowsHookEx` 返回值未检查。`src/platform.rs:279-283` 的 `KeyState` 只跟踪
Ctrl/Win，Alt+字母会被 `classify` 判成 `KeyKind::Char` 计入击键并把会话判为「已开打」。

- [x] `take()`/`set_active` 链路检测「active 但长时间无回调」→ 卸载重装；卸载失败
  记日志并把 `self.hook` 置回 `None`。
- [x] `KeyState` 增加 `alt` (VK_MENU/VK_LMENU/VK_RMENU) 并纳入 `shortcut` 判定；
  单测钉住 Alt+字母不计击键。

### 20. `build.rs` 版本号与文件说明

`build.rs:13-16` 用 `env!("CARGO_PKG_VERSION")` 在编译期把版本烧进资源段，
`rerun-if-changed` 不保证重编译 build script 本体，可能产出版本资源过期的 exe
(`build.ps1:125` 的自检正是在兜这个)；`build.rs:21` 的 `FileDescription` 硬编码
「智能跟打器 v2」，升 3.x 时会与 ProductVersion 脱节。

- [x] 改运行时 `std::env::var("CARGO_PKG_VERSION")`；`FileDescription` 由主版本号拼出。
- [x] `build.rs:93-108` 的 `GetModuleHandleW` 挪到 `kernel32` extern 块 (现在写在
  `user32` 块里纯属侥幸能链)。

### 21. 死条件、重复校验与注释漂移

- [x] `src/app.rs:418` 与 `1029-1031` 的 `set_disabled(!page.has_nav() && page != Page::Typing)`
  恒为 `false`：删掉或写成显式白名单。
- [x] 重名校验写了两遍 (`app.rs:2163-2184` 与 `2843-2869`)：提取 `rename_validity()` 共用。
- [x] `app.rs:1522-1524` 注释称按键拦截器在 `Self::new`，实际在 `wire` (831-862)：改引。
- [x] `src/pages/articles.rs:853-855` 的 `clamp(1, 200)` 与 `MAX_GENERATED_ARTICLES` 统一。
- [x] `src/pages/typing.rs:441-451` 录入区高度下限误用 `ARTICLE_MIN_HEIGHT`，改
  `INPUT_MIN_HEIGHT`，窗口过矮时给整块最小高度短路。
- [x] `src/article/scramble.rs:67-73` 的 `from_clock` 注释称连续两次不会同种子 ——
  加进程内自增计数器混入；`below` 的取模偏差顺手改拒绝采样。
- [x] `src/article/seed.rs:6-9` tags 元组第三列全项目无人读取：删除或真正启用。

### 22. 杂项：导入、Markdown、日志、路径回退

- [x] `src/article/mod.rs:643-645` 的 `normalise_content` 去首部空行用 `lines.remove(0)`，
  O(n²)：改记首/尾非空下标后 `drain`/`truncate`。
- [x] `src/article/mod.rs:694-699` 的 `is_ordered_list_item("2.5 版本")` 会把正文当列表剥掉：
  要求序号后紧跟空白才命中，且最多剥一层。
- [x] `src/rime/dict.rs:345-352` 的 `decode_text` 补 UTF-16 BOM 识别；GBK 兜底
  `had_errors` 时给「疑似编码不对」的加载警告。
- [x] `src/rime/dict.rs:578-590` 的 `parse_plain_table` 按空格切列会截断含空格词组：
  优先按首个 Tab/逗号切两列，无 Tab 才退回按空格。
- [x] `src/main.rs:42-44` 与 `src/app.rs:615-626` 各自 resolve 数据目录、失败静默回退
  `"."`：resolve 只做一次往下传，失败弹窗/写 stderr 而不是默默换目录。
- [x] `src/applog.rs:26-30` 日志轮转只在 init 查一次：`write` 前查大小滚动到
  `app.log.1`。
- [x] `src/app.rs:1704-1732` 打字页失焦就抢焦点：鼠标划选文章会被打断，
  改为只在「上次交互是键盘」或面板全关时 refocus。
- [x] `src/pages/typing.rs:253-264` 每帧 `split_whitespace` 收集不熟词：载入时缓存快照。
- [x] `src/online.rs`/`src/panels.rs` 释义与渲染处若干 `set_*` 每帧无条件同步：
  先比较旧值、变了才 `update`。

### 23. 结构与测试盲区

- [x] `src/app.rs` (3279 行) 拆分：AI 配置 CRUD + 模型缓存 (2190-2628) → 新 `ai_config.rs`，
  导入批次状态机独立；`on_capture_changed` (1609-1702) 按「计时起点 / 慢打收录 /
  错词记账 / 完成播报」拆四个私有函数。
- [ ] 补关键单测：`markdown_to_text` / `strip_inline_markdown` / `strip_block_marker`
  (围栏、HTML、表格、转义)、`normalise_content`、`cap_content`、`make_id`；
  `engine::sync_from_text` / `target_stream` (非 BMP、组合字符、CRLF)；
  `shuffle_words` 字符守恒 (第 1 条)、`cn_seg::hmm::hmm_cut` 兜底路径、
  `engine::error_units` 切分一致性、`Metrics::compute` 的 `pos > total_chars` 边界。

## 待确认 (不阻塞编码)

- 释义缓存的 TTL 与「清空缓存」入口放设置页哪一区，等用户定。
- 第 16 条反向消歧是删是修：删掉最省事，但与上游 rust-cn-seg 行为分叉。

## 验证

- [ ] 每项改完跑 `cargo test` 与 `cargo check --all-targets`；收尾统一
  `cargo clippy --all-targets --locked -- -D warnings` 与 `cargo fmt --check`。
- [ ] 第 1、12、13 条用「含破折号/书名号/制表符/组合字符」的样本文章过一遍全流程。
- [ ] 第 2、5 条的恶意名字样本只进单测，不做真实外联复现 (UNC 探测会真的出网)。
- [ ] 第 6、7、8 条用 2 万字文章对比改前改后的输入延迟与帧耗时
  (`utils/window_capture.py` 抓图不掉帧即可作粗标准)。
- [ ] 第 9、10 条用深层嵌套假页面与超大假 zip 回归「报错不崩溃」。

## 提交计划 (每项一条，先安全后性能)

1. `docs: 添加项目质量审核的 TODO 清单` (本文件)
2. `fix: 分词乱序不再丢标点字符`
3. `fix: 校验码表与文章的路径成分`
4. `fix: AI 测试回调不再吞掉新配置行`
5. `fix: 配置解析失败时做字段级容错`
6. `perf: 打字页统计与下划线改为缓存`
7. `fix: 配置落盘加防抖`
8. `fix: DOM 遍历加深度上限`
9. `fix: 归档解压加大小预算与临时目录`
10. `fix: 原子写的临时文件名加随机后缀`
11. `fix: 目标字符过滤隐形字符并归一`
12. `docs: 更新项目文档`
13. 低优先级各项按「一批一条 `chore`」合并提交。

每条提交前跑 `cargo test` 与 `cargo check --all-targets`，保证每条单独都是绿的。
