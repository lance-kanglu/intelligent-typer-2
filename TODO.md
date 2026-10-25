# TODO：打字页四项调整

> 基线：`0cb6cfb`，`cargo test` 213 通过 / 4 忽略，工作区干净。
> 范围：`src/config.rs`、`src/panels.rs`、`src/pages/{typing,settings}.rs`、`src/app.rs`、
> `src/typing/engine.rs`，加 `README.md` 同步。
> 用法：完成一项勾一项；全部收尾后按旧例删掉本文件 (`f4ff3f6` 就是这么做的)。
> 第二轮 (2026-10-25)：用户追加两条修改，基线 `a725d87`，见第 5、6 条。
> 第三轮 (2026-10-25)：再追加一条功能，基线 `b1d3ffa`，见第 7 条。

## 已确认的决定

- 第 2 条：下划线模式只换「当前字词」的表现形式 —— 文字颜色取未打字的颜色
  (`palette.article_dim`)，下方补一条同色的线；已完成 / 打错字的着色不变。
- 第 3 条：文章列表首尾**循环**。最后一篇按 Tab 回到第一篇，第一篇按 Shift+Tab 到最后一篇。
- 第 4 条：**一次退格 = 末尾程序补的空白 + 它前面的那一个字**，一起删掉；按一次就真的
  退回一个字。打错字时原本就能退格，行为不变。
- 第 5 条 (第二轮)：下划线整体再向下偏移 **1 逻辑像素**；线宽、颜色不变。
- 第 6 条 (第二轮)：Tab / Shift+Tab 的顺序改为**跟随文章表格当前的临时列排序**
  (还没排过序时就是文章库默认顺序)。

## 1. 快捷设置去掉「字号」与「录入区高度」

目标：打字页顶栏「快捷设置」面板只剩三组单选 (文章字词、高亮字词、自动空格)；
设置页「打字」里的字号与录入区高度照旧保留。

- [x] `src/panels.rs:516-654`：`QuickSettings` 删掉 `font` / `input_height` 两个字段，
  构造与 `sync` 里对应的下标计算、`ChoiceRadioGroup` 构造、`set_selected` 一并删掉。
  注意 `FontTier` / `InputHeightMode` 在 `SettingsPanel` 里还在用，导入不要一起删。
- [x] `src/pages/typing.rs:350-375`：面板去掉 `quick_group("字号", …)` 与
  `quick_group("录入区高度", …)`；`quick_group` 的注释「五组并排成五列」改成三组三列。
- [x] `src/pages/typing.rs:24-29`：`QUICK_SETTINGS_WIDTH` 540 改 360
  (三组最宽的是「自动空格」的「仅分词乱序时开启」：80 + 80 + 136 + 两道 16 的间隙 +
  32 的内边距 = 360)，同时改掉那行注释里的「五组…五列」。`QUICK_SETTINGS_TOP` 不动。
- [x] `src/app.rs:975-983` 的 `set_font_tier` 与 `:1405-1413` 的 `set_input_height_mode`
  注释里「快捷设置」字样去掉，它们此后只归设置页调用。
- 验收：面板只剩三组、宽度没有空白也没被压窄；设置页两个下拉仍能改并落盘；
  抓图核对 light / dark 各一张。**已完成**：`target/todo-quick-light.png` 与 `target/todo-quick-dark.png` 都是三组并排、宽度正好。

## 2. 设置页新增「当前字词显示」 (高亮 / 下划线)

目标：设置页「打字」多一个下拉，两个选项「高亮」「下划线」，默认高亮；
选下划线后，打字页文章区当前字词从「主题色底反色」变成「下方一条线与未打字的字同色」。

- [x] `src/config.rs:290-312` 之后新增枚举，照 `AutoSpaceMode` / `InputHeightMode` 的形状写：

  ```rust
  /// 「当前字词显示」：反色高亮，或只加一条下划线。
  pub enum CurrentWordStyle {
      #[default]
      Highlight,
      Underline,
  }
  ```

  带 `#[serde(rename_all = "snake_case")]`、`all()`、`label()` (高亮 / 下划线)。
- [x] `src/config.rs:317-366`：`UiConfig` 加 `pub current_word: CurrentWordStyle`，
  `Default` 里给 `Highlight`。落盘字段名是 `current_word`，旧配置缺字段时由
  `#[serde(default)]` 补默认值。
- [x] `src/config.rs:607-623` 一带补测试：默认是「高亮」、`all()` 的标签顺序、
  `serde_json::to_string` 的字面量 (`"highlight"` / `"underline"`)、旧配置缺字段回落默认。
- [x] `src/panels.rs:656-687` 的 `SettingsPanel` 加 `current_word_select: Entity<GradientSelect>`；
  在 `:812-823` 附近用同一个 `enum_select` 构造 (宽度 `SETTINGS_SELECT_WIDTH`)，动作接
  `AppView::set_current_word_style`。
- [x] `src/app.rs:1370-1380` 一带新增 setter：改配置、`save_config`、
  状态栏「当前字词显示已切到「…」」，照 `set_hint_mode` 的写法。
- [x] `src/pages/settings.rs`：`:229-271` 的 `selections` 加这一项 (每帧从配置同步选中项与宽度)；
  `:365-411` 的 `typing_section` 排成两行 —— 第一行 字号 / 文章字词 / 高亮字词 / 当前字词显示，
  第二行 自动空格 / 录入区高度；`:366-370` 的说明文字补上这个设置。
- [x] `src/pages/typing.rs:549-608` 的 `article_text` / `style_of`：当前单元按配置分两路。
  高亮这一路保持现状；下划线这一路：

  ```rust
  HighlightStyle {
      color: Some(palette.article_dim),
      underline: Some(UnderlineStyle {
          thickness: px(2.),
          color: Some(palette.article_dim),
          wavy: false,
      }),
      ..Default::default()
  }
  ```

  `UnderlineStyle` 由 `gpui_kit::*` 带出 (`gpui-pre` 的 `style.rs`)，文字装饰真的会画出来，
  不必自绘。线宽 2px 是初值，抓图后按观感再调 (`font_size` 的 1/10 也能试)。
- 注：内置下划线的纵向位置由字体度量算出，`UnderlineStyle` 没有 offset 字段，所以位置
  改不了；第 5 条把这条线改成自绘的一层，再向下 1 逻辑像素。
- 验收：设置页切到「下划线」后，文章区当前字词没有底色、下面有一条与未打字同色的线；
  切回「高亮」立即恢复反色；重启后设置保留；深浅色各抓一张图。**已完成**：
  `target/todo-current-word-open.png` (下拉两项)、`target/todo-underline-light.png` 与
  `target/todo-underline-dark.png` (下划线，放大看线与未打字同色)、
  `target/todo-nav-click.png` (默认高亮仍是反色底)；点选「下划线」后状态栏提示出现，
  结束运行后已把真实 `config.json` 还原。

## 3. 打字页用 Tab / Shift+Tab 切换文章

目标：在「还没开打」或「已经打完」时，Tab 切到文章列表里的下一篇，Shift+Tab 切到上一篇，
到头循环；打到一半按 Tab 不换文章 (仍像现在一样被丢掉，不会插进缩进)。

- [x] `src/typing/engine.rs:206-218` 加一个只读访问器：

  ```rust
  /// 这一轮是否已经开打：出现过一次输入或一下实按键。
  pub fn has_started(&self) -> bool { self.started }
  ```

- [x] `src/app.rs:813-823` 现有的 `cx.intercept_keystrokes` 里扩展 (Tab 的键绑定比元素
  上的键监听先分发，只能拦在这一层)：
  - `event.keystroke.key == "tab"` 且焦点在录入框时照旧 `cx.stop_propagation()`；
  - 带 Ctrl / Alt / Win 时只拦住、不切换；
  - 否则按 `modifiers.shift` 取方向，调 `AppView` 上新加的方法。
    回调里同时有 `&mut Window` 与 `&mut App`，用 `weak.update(cx, |this, cx| this.xxx(dir, window, cx))`
    把窗口一起传进去即可；若借用检查不让，退回 `cx.defer` + `window.window_handle().update(...)`
    的写法 (`src/panels.rs:561-571` 已有同样的模式)。
- [x] `src/app.rs:1433` 的 `type_article` 附近新增：

  ```rust
  /// Tab / Shift+Tab：切到文章列表里的下一篇 / 上一篇，到头循环。
  pub fn tab_switch_article(&mut self, direction: isize, window: &mut Window, cx: &mut Context<Self>)
  ```

  规则：
  - `page == Page::Typing`、`dialog.is_none()`、`!quick_settings_open` 才动手；
  - 没有会话时不切换；会话已开始且还没打完 (`has_started() && !is_finished()`) 时不切换 ——
    打到一半按 Tab 不换文章；
  - 取 `self.base_article` 的 id，在 `repo.items()` 里找当前位置，`(index + direction).rem_euclid(len)`
    取下一篇，直接复用 `open_article` (它会重置录入框、写 `last_article`、状态栏提示「已载入《…》」)；
  - 顺序按文章库的默认顺序 (`src/article/mod.rs:281-288`，修改时间倒序) —— 与文章列表
    的默认顺序一致；表格列排序只是表格内的临时显示顺序，不参与。
    **第 6 条改掉了这个口径**：现在跟随表格当前的临时列排序。
- 验收：还没打字时按 Tab 切到下一篇、Shift+Tab 切回；打完一篇按 Tab 继续下一篇；
  最后一篇按 Tab 回到第一篇；打到一半按 Tab 什么都没发生且录入框没有插进 Tab 字符。
  **已验证**：真实按键注入下 Tab 依次载入 `(01/03)` → `(02/03)`，Shift+Tab 回到
  `(01/03)`，状态栏与左栏标题同步 (见 `target/todo-tab-1-next.png` 等)；先敲一个字母
  再按 Tab 不换文章、录入框只有那个字母 (见 `target/todo-tab-4-after-typing.png`)；
  首尾循环由 `adjacent_article_index_walks_and_wraps` 单测覆盖。

## 4. 自动空格下允许退格

现状根因 (已用临时测试复现)：`Session::sync_from_text` 在「用户敲下的都对上」时会算出
要补进录入框的空白 (`src/typing/engine.rs:426-438`)，界面把它插到光标处
(`src/app.rs:1420-1431` 的 `sync_capture`)。用户退格删掉这个补的空格后，下一次同步
算出的还是同一段空白，于是**删了又立刻补回来**，看起来就是「全对的时候不允许退格」；
有错字时 `all_matched` 为假、不补空白，所以能退。

做法 (已与用户确认)：拦截退格，把末尾程序补的空白**连同它前面那一个字**一起删掉。

- [x] `src/app.rs:100-116` 的 `TypingView` 加 `auto_filled: String` (最近一次真正插进
  录入框的空白)，`:143-158` 初始化成空串，`:161-169` 的 `reset_measure` 里清空。
- [x] `src/app.rs:1420-1431` 的 `sync_capture`：进来先看录入框文本是否仍以 `auto_filled`
  结尾，不是就清掉记录；`take_pending_auto_space` 拿到非空 `fill` 并 `insert` 成功后
  把 `auto_filled` 记为这个 `fill`。
  (补空格走的是静默路径，但 `insert` 仍会排一个 `InputEvent::Change`，随后那一次
  重新同步拿到的文本仍以它结尾，所以记录不会被误清。)
- [x] `src/app.rs:813-823` 的拦截器加 `"backspace"` 分支：无 Ctrl / Alt / Win、录入框
  有焦点、`auto_filled` 非空、录入框文本以它结尾、光标就在末尾且没有选区时，
  用 `state.set_selected_range(range, cx)` + `state.replace("", window, cx)` 删掉
  「补的空白 + 前一个字」 (纯函数见下一条)，然后 `cx.stop_propagation()`；
  其余情况原样放行，普通退格不受影响。
- [ ] 在 `src/app.rs` 里加一个可单测的纯函数：

  ```rust
  /// 自动空格下按退格要删掉的字节区间：末尾程序补的空白 + 它前面的一个字符。
  fn auto_space_backspace_range(value: &str, filled: &str) -> Option<Range<usize>>
  ```

  单测覆盖：普通空格、全角空格 (U+3000，多字节)、文本只有补的空白 (没有前一个字)、
  `filled` 不在末尾 (返回 `None`)。
- [x] 回归测试：修复落在按键拦截层，单测放在 `src/app.rs` 的 `mod tests` ——
  `auto_space_backspace_range_takes_the_fill_and_one_char` 钉住要删的区间 (含全角空格
  与「没有前一个字」)，`backspace_over_auto_space_steps_back_without_refilling` 用
  `Session` 模拟「打对两个字 → 插入补的空白 → 按算出的区间删除 → 再同步」，
  断言位次退回「期」且 `take_pending_auto_space` 为空。
- 验收：分词乱序 + 自动空格，连续打对几个词后按一次退格 —— 文章高亮退回一个字、
  录入框末尾的补空格一起消失，接着打能正常继续并重新补空格；打错字时退格仍然只删一个字符；
  退格数照旧由键盘钩子记，不受影响。**已验证** (自动空格 = 总是开启、原文顺序、
  粘贴前两个词 `光 苛` 制造「全对 + 补了空格」的状态)：
  `target/todo-bs-1-pasted.png` 录入框 `光 苛 `、高亮在下一个字 `陛`；
  `target/todo-bs-2-backspace.png` 按一次退格后录入框回到 `光 `、高亮退回 `苛`、
  进度 2.8% → 1.4%，退格计 1；
  打错一个字后 `target/todo-bs-3-wrong.png` → `target/todo-bs-4-wrong-backspace.png`
  只删掉那个错字，普通退格没被影响。

## 5. 下划线再向下偏移 1 逻辑像素

背景：`HighlightStyle.underline` 画在哪由字体度量决定 —— gpui-pre 的
`underline_y_offset(line_height, ascent, descent)` (见 `text_system.rs:58`，`line.rs:550` 调它)，
`UnderlineStyle` 只有 `thickness` / `color` / `wavy`，**没有 offset 字段**，所以内置下划线
挪不动。要低 1 逻辑像素只能自己画这一层。

- [x] `src/pages/typing.rs` 的 `article_text`：下划线模式不再给当前单元设
  `HighlightStyle.underline`，文字色仍取 `palette.article_dim`；外层容器加 `.relative()`，
  把线画成绝对定位的 2px div。
- [x] 位置计算沿用文章滚动那一套：`TextStyle` + 字号 + `line_height()` + 同一个
  `wrap_width` (`article_scroll.bounds().width - 2 * ARTICLE_PAD_X`) 调一次 `shape_text`；
  当前单元的字节区间取 `session.byte_of[pos]` 到最后一个字 `+ len_utf8`。
- [x] 线的 x 用 `WrappedLine` 的 `unwrapped_layout.x_for_index()` 算 (与
  `position_for_index` 同一口径，按折行起点减去本行偏移)；y =
  `(前面已排的行数 + 段内行号) * line_h + underline_y_offset(line_h, ascent, descent) + 1.0`；
  跨折行的词按行切段，每段都画。
- [x] 首帧 `article_scroll.bounds()` 还是 0 时不画 (与自动滚动同一道门槛)，下一帧补上；
  已经打完 (`is_finished`) 时照旧不画。
- 验收：线的位置比原来低 1 逻辑像素 (200% 缩放下是 2 物理像素)，线宽 2px、颜色与未打到的
  字一致；多字词跨行时每段都有线；放大抓图与改前对比。**已验证**：同一字号下量线所占的
  物理行，改前是 240~243、改后是 242~245 —— 正好低 2 物理像素 (= 1 逻辑像素)，厚度不变；
  最长匹配下「盼望」两个字整词都有线 (`target/todo-underline-word.png`)。跨折行的切段
  与内置下划线用同一套 `x_for_index` 口径，没有单独造换行场景截图。

## 6. 文章切换跟随文章表格的临时列排序

背景：第 3 条用的是文章库默认顺序，表格的列排序只存在 delegate 里。

- [x] `src/pages/articles.rs` 的 `ArticlesTable` 加 `pub fn ordered_ids(&self) -> Vec<String>`，
  按 `self.rows` 当前顺序 (排序过的就是排好的) 取 id。
- [x] 同文件的 `sync_article_table` 改成 `pub(crate)`：还没进过文章页时 delegate 里的
  rows 是空的，按 Tab 前必须先同步一次快照。
- [x] `src/app.rs` 的 `tab_switch_article`：先 `sync_article_table(self, cx)`，再用
  `self.article_table.read(cx).delegate()` 的 `ordered_ids()` 找当前位置，循环取下一篇，
  再 `repo.get(id)` 载入；表格没排过序时 rows 就是文章库默认顺序，行为与现状一致。
- [x] 单测：`ArticlesTable::ordered_ids` 按 rows 顺序返回 id (直接摆几行
  `ArticleRow` 进去，不需要窗口)。
- 验收：文章页点「文章名称」升序后回打字页，Tab 按标题顺序切换；换「修改时间」排序后
  Tab 跟随新顺序；`config.last_article`、左栏标题与状态栏提示三者对得上。**已验证**：
  按「文章名称」升序排好 (顺序是 Youth、一级字表、一级简码、不熟字词、…) 后回打字页，
  当前是「一级简码」，按一次 Tab 载入「不熟字词」—— 正是排序表里它的下一行；
  `config.last_article` 同步变成 `不熟字词-…`，状态栏与左栏标题也都是它
  (`target/todo-order-1-sorted.png`、`target/todo-order-3-after-tab.png`)。

## 7. Esc 连按：重来之后再按一次重新乱序

目标：打字页第一次按 Esc 仍是「重来」 (成绩清零、回到开头)；如果重来之后还没开始打字，
再按一次 Esc、且「文章字词」是简单乱序或分词乱序时，重新打乱一次 —— 换一个词序重练
同一篇，连按可以一直换。

- [x] `src/app.rs` 的 `TypingView` 加 `esc_restarted: bool` (上一次 Esc 是重来、之后还没
  打字)，初始化为 false，`start_practice` 重新派生练习文本时清掉。
- [x] `restart`：标记为真、当前模式是乱序、且有 `base_article` 时，用 `start_practice`
  按新的随机数重新派生练习文本，状态栏提示「已按「简单乱序 / 分词乱序」重新打乱：
  成绩清零，回到文章开头」；否则走原来的重置路径。两条路径结束时都把标记置真，
  于是连按 Esc 会一直重新打乱。
- [x] 清标记的时机：录入框出现非空文本 (`on_capture_changed`)，以及底层键盘钩子记到
  实按键 (`drain_key_presses` 里分类为 [`KeyKind::Char`]) —— 输入法预编辑期间文本还没
  上屏，只看文本会漏掉「已经开打」。
- [x] 抽一个纯函数 `reshuffles_on_escape(esc_restarted, order)` 并单测：正常顺序永远
  false，两个乱序档只有「已重来」时才 true。
- 验收：分词乱序下按 Esc → 状态栏「已重来」、文章顺序不变；再按 Esc → 文章换序、
  状态栏「已按「分词乱序」重新打乱」、进度归零；打一个字后再按 Esc 回到「已重来」；
  正常顺序下连按两次 Esc 都只有「已重来」。**已验证** (真按键注入)：
  `target/todo-esc-words-1-restart.png` 第一次 Esc 文章不动、状态栏「已重来」；
  `target/todo-esc-words-2-second.png` 第二次 Esc 整篇换序、状态栏
  「已按「分词乱序」重新打乱：成绩清零，回到文章开头」；
  `target/todo-esc-words-3-after-typing.png` 打一个字再按 Esc 回到「已重来」且顺序不再变；
  `target/todo-esc-normal-2-second.png` 正常顺序连按两次都只是「已重来」。

## 文档同步

- [x] `README.md:86`：当前字词「用主题色底高亮」补一句可切下划线；录入区 Tab 那句
  「**Tab 键一律被丢掉**」改成「Tab / Shift+Tab 在未开打或打完后切换文章，其余情况下
  一律丢掉」。
- [x] `README.md:100-104` 的按键表加一行 `Tab` / `Shift+Tab` (切下一篇 / 上一篇，首尾循环)。
- [x] `README.md:98` 快捷设置：五组 → 三组，删掉「字号」「录入区高度」两个名字。
- [x] `README.md:132` 设置页「打字」：五个下拉 → 六个；`:134-141` 的表格加
  「当前字词显示 | 高亮、下划线 | 默认高亮；下划线时当前字词改用与未打字同色的下划线」；
  `:142` 快捷设置那句改成「三组」并注明不含字号与录入区高度。
- [x] `README.md:146` 自动空格段补上退格行为：退格会连同补的空格一起退回上一个字。
- [x] `README.md` 的按键表与文章列表段：Tab 的顺序注明「跟随文章列表当前的列排序」，
  文章列表段补一句列头排序图标的用法 (降序 → 升序 → 默认)。
- [x] `README.md` 三处补 Esc 连按：打字页那段、按键表的 Esc 行、文章字词的「重来」说明。
- [x] 版本号与「更新说明」：`Cargo.toml` 从 `2.3.1` bump 到 `2.4.0` (README 写 v2.4)，
  `Cargo.lock` 同步，README 更新说明补 `### v2.4` 与「当前版本」两处；tag `v2.4` 已打。

## 验证

- [x] `cargo test` 与 `cargo check --all-targets` 零告警；`cargo clippy --all-targets --locked -- -D warnings`
  与 `cargo fmt --check` 也干净。最终一轮：218 通过 / 4 忽略。
- [x] 抓图核对 (脚本没有 `--env`，先在 PowerShell 里设环境变量再起程序)：

  ```powershell
  $env:ITYPER2_PAGE='typing'; $env:ITYPER2_THEME='light'
  python utils/window_capture.py --launch-exe target\debug\IntelligentTyper2.exe --kill --out target\todo-typing-light.png
  ```

  需要核对的画面：快捷设置三组 (light / dark)、下划线模式 (light / dark)、设置页六个下拉。
  **已完成**：`target/todo-quick-light.png`、`target/todo-quick-dark.png`、
  `target/todo-underline-light.png`、`target/todo-underline-dark.png`、
  `target/todo-settings-light.png`。
- [x] 第二轮 (第 5、6 条) 的门禁同样全绿：格式、Clippy 与 `cargo test` 219 通过 / 4 忽略；
  下划线与排序切换都抓图核对过 (见各条验收)。
- [x] 第三轮 (第 7 条) 同上：格式、Clippy 与 `cargo test` 220 通过 / 4 忽略；Esc 连按用
  真按键注入核对过 (见该条验收)。
- [x] Tab / 退格这类必须真按键的行为：单测覆盖纯逻辑，另外用 `SetCursorPos` + `mouse_event` /
  `keybd_event` 注入真按键核对过 —— Tab 切换见 `target/todo-tab-*.png`，退格见
  `target/todo-bs-*.png`。

## 待确认 (不阻塞编码)

- ~~文章列表顺序~~：已按第 6 条改成跟随文章表格当前的临时列排序。
- ~~是否要 bump 版本号~~：已按用户要求 bump 到 `2.4.0` 并打 tag `v2.4`。

## 提交计划 (每项一条，先小步后风险)

1. `docs: 添加打字页调整的 TODO 清单` (本文件)
2. `refactor: 快捷设置去掉字号与录入区高度`
3. `feat: 添加当前字词显示方式设置`
4. `feat: 打字页用 Tab 切换文章`
5. `fix: 允许在自动空格下退格`
6. `docs: 更新项目文档`
7. `fix: 下划线再向下偏移 1 逻辑像素`
8. `feat: 文章切换跟随表格排序`
9. `docs: 更新项目文档`
10. `feat: 重来之后再按 Esc 重新乱序`
11. `docs: 更新项目文档`

每条提交前跑 `cargo test` 与 `cargo check --all-targets`；改动集中在 `app.rs` 时按文件
拆不开的部分用快照重建，保证每条提交单独都是绿的。
