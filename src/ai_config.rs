//! 「设置 → AI 配置」与模型缓存。
//!
//! 新增 / 测试 / 保存 / 删除 / 改名一份配置，以及 `/models` 名单的缓存与后台
//! 拉取都归这里。`AppView` 的字段仍留在 app.rs，这里只搬方法。

use gpui_kit::component::input::InputEvent;
use gpui_kit::*;
use gpui_kit_skeuomorph::GradientButton;

use crate::app::{AppView, DialogState};
use crate::config::AiProvider;
use crate::pages::settings::PendingAi;
use crate::ui::widgets::{CellTextField, TextField};

impl AppView {
    /// 把模型下拉切到 `name` 这份配置的模型列表：有缓存就直接用，没有就后台拉取。
    ///
    /// 启动时不调用这里：只在切换配置、新增配置与手动「获取」时才发请求。
    /// 拉取进度由状态栏按 [`Self::ai_models_loading`] 推导，结果 (成功条数或失败原因) 也写状态栏。
    pub(crate) fn load_ai_models(&mut self, name: String, cx: &mut Context<Self>) {
        if name.is_empty() {
            return;
        }
        let Some(provider) = self.config.ai_provider(&name).cloned() else {
            return;
        };
        // 缓存与去重都按「地址 + Key」算：同名配置换了地址或 Key 就该重新拉。
        let key = provider.cache_key();
        if let Some(models) = self.ai.model_cache.get(&key).cloned() {
            self.apply_model_options(&name, &models, cx);
            return;
        }
        if self.ai.model_loading.contains(&key) {
            return;
        }
        self.ai.model_loading.insert(key.clone());
        self.ai.model_options.clear();
        self.ai.model.update(cx, |select, cx| {
            select.set_options(Vec::<String>::new(), cx);
            select.clear_selected(cx);
        });
        // 状态栏从 `model_loading` 推导进度，这里主动重绘一次让提示立即出现。
        cx.notify();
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
                            this.apply_model_options(&name, &models, cx);
                            this.set_status(
                                format!("已获取「{name}」的 {} 个模型", models.len()),
                                cx,
                            );
                        }
                    }
                    Err(error) => {
                        crate::applog::write(&format!("获取模型列表失败：{name}：{error}"));
                        // 只有仍是当前配置时才把错误摆到状态栏，过期的失败直接丢掉。
                        if unchanged && this.config.ui.ai_provider == name {
                            this.set_error(format!("获取模型列表失败：{error}"), cx);
                        }
                    }
                }
                cx.notify();
            },
        );
    }

    /// 「获取」：跳过缓存，重新请求当前配置的模型列表。
    pub fn refresh_ai_models(&mut self, cx: &mut Context<Self>) {
        let name = self.config.ui.ai_provider.clone();
        let Some(provider) = self.config.ai_provider(&name).cloned() else {
            self.set_error("还没有 AI 配置，先到「设置 → AI 配置」新增一条", cx);
            return;
        };
        self.ai.model_cache.remove(&provider.cache_key());
        self.load_ai_models(name, cx);
    }

    /// 当前配置的模型列表是否正在拉取：状态栏据此显示进度。
    pub(crate) fn ai_models_loading(&self) -> bool {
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
    pub(crate) fn ensure_model_selected(&mut self, cx: &mut Context<Self>) {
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
        // 「测试」刚拿到的名单，删除 / 改名后就等用户点「获取」。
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
        session: u64,
        name: String,
        base_url: String,
        api_key: String,
    ) -> PendingAi {
        let name = CellTextField::small(window, cx, name, "不可留空");
        let base_url = CellTextField::small(window, cx, base_url, "例如 https://api.deepseek.com");
        let api_key = CellTextField::small_masked(window, cx, api_key, "例如 e510a3e3xxxxxxxx");
        // 单元格输入框不挂自己的菜单：右键菜单由表格统一弹出，避免两层菜单抢焦点。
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
            session,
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
            // 正在测试的这一行还没结束：此时点「新增」只是重复点击，不是新开一行。
            if self.settings.testing_ai.is_some() {
                self.set_status("接口测试中，请稍候", cx);
            } else {
                self.set_status("先把正在填写的那条配置处理完", cx);
            }
            return;
        }
        let session = self.settings.next_ai_session();
        self.settings.pending_ai = Some(Self::pending_ai_row(
            window,
            cx,
            session,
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
        let session = self.settings.next_ai_session();
        self.settings.pending_ai = Some(Self::pending_ai_row(
            window,
            cx,
            session,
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
        // 取消的这一行如果正在测试，把测试状态一并清掉：迟到的结果会因会话号对不上
        // 被丢弃，用户马上就能新开一行并重新测试。
        let session = self
            .settings
            .pending_ai
            .as_ref()
            .map(|pending| pending.session);
        self.settings.pending_ai = None;
        if session.is_some() && self.settings.testing_ai == session {
            self.settings.testing_ai = None;
        }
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
    /// `None` 表示跳过 `/models` 测试，模型名单等用户点「获取」。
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
        if self.settings.testing_ai.is_some() {
            self.set_status("接口测试中，测试结束后再保存", cx);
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
        self.set_status(format!("「{name}」已添加；点「获取」获取模型列表"), cx);
    }

    pub fn test_and_add_ai(&mut self, cx: &mut Context<Self>) {
        if self.settings.testing_ai.is_some() {
            self.set_status("接口测试中，请稍候", cx);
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
        let Some(session) = self
            .settings
            .pending_ai
            .as_ref()
            .map(|pending| pending.session)
        else {
            return;
        };
        self.settings.testing_ai = Some(session);
        self.settings.pending_ai_error = None;
        self.set_status("正在测试接口…", cx);
        let test = provider.clone();
        self.run_background(
            cx,
            move || crate::ai::fetch_models(&test),
            move |this, result, _window, cx| {
                // 只有「发起测试的那一行 + 发起测试的那一次」才收结果。测试在途时
                // 取消再新开一行、或者又点了一次测试，旧请求回来时会话号就对不上。
                let current = this.settings.pending_ai.as_ref().map(|pending| {
                    (
                        pending.session,
                        AiProvider {
                            name: pending.name.text(cx).trim().to_string(),
                            base_url: pending.base_url.text(cx).trim().to_string(),
                            api_key: pending.api_key.text(cx).trim().to_string(),
                        },
                    )
                });
                let applies = ai_test_result_applies(
                    session,
                    this.settings.testing_ai,
                    current.as_ref().map(|(row, fields)| (*row, fields)),
                    &provider,
                );
                // 有更晚的一次测试在跑：这次的结果连状态都不该碰。
                if this
                    .settings
                    .testing_ai
                    .is_some_and(|active| active != session)
                {
                    return;
                }
                if this.settings.testing_ai == Some(session) {
                    this.settings.testing_ai = None;
                }
                if !applies {
                    this.settings.pending_ai_error = None;
                    let message = match &current {
                        None => "测试结果已过期：这一行已被取消",
                        Some((row, _)) if *row != session => "测试结果已过期：已经换了新的一行",
                        Some(_) => "测试结果已过期：测试期间配置被修改，请重新测试",
                    };
                    this.set_status(message, cx);
                    cx.notify();
                    return;
                }
                match result {
                    Ok(models) => {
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
}

/// 一次接口测试的结果能不能落到当前这一行：会话号相同，且三个字段在测试期间没改过。
///
/// 只看 `pending_ai.is_none()` 不够：测试在途时取消再新增，旧结果回来时会看到新的
/// 一行并把点击时的旧字段提交进去；测试期间编辑字段同样会被旧值回滚。
fn ai_test_result_applies(
    session: u64,
    testing: Option<u64>,
    pending: Option<(u64, &AiProvider)>,
    tested: &AiProvider,
) -> bool {
    testing == Some(session)
        && pending.is_some_and(|(row, fields)| row == session && fields == tested)
}

#[cfg(test)]
mod tests {
    // 不用 `use super::*`：父模块 glob 进来的 `gpui_kit::*` 里也有 `test` 宏。
    use super::{AiProvider, ai_test_result_applies};

    fn ai_provider() -> AiProvider {
        AiProvider {
            name: "本地".into(),
            base_url: "https://api.example.com".into(),
            api_key: "key".into(),
        }
    }

    /// 接口测试的结果只落到「发起测试的那一行」：取消、新开一行、测试期间改字段，
    /// 旧结果都必须丢弃，否则新行会被旧值吞掉或回滚。
    #[test]
    fn ai_test_results_only_apply_to_the_same_unchanged_row() {
        let tested = ai_provider();
        // 同一行、字段没改、测试仍是这一次：收下。
        assert!(ai_test_result_applies(
            1,
            Some(1),
            Some((1, &tested)),
            &tested
        ));

        // 测试在途时取消：行没了，结果是过期的。
        assert!(!ai_test_result_applies(1, None, None, &tested));

        // 取消后又新开一行 (字段可以完全一样)：会话号不同，不能落进新行。
        let new_row = ai_provider();
        assert!(!ai_test_result_applies(
            1,
            Some(2),
            Some((2, &new_row)),
            &tested
        ));

        // 同一行在测试期间改了字段：提交旧值就是回滚，结果作废。
        let edited = AiProvider {
            name: "本地".into(),
            api_key: "new-key".into(),
            ..tested.clone()
        };
        assert!(!ai_test_result_applies(
            1,
            Some(1),
            Some((1, &edited)),
            &tested
        ));
    }
}
