//! 文章导入批次：普通文件直接落盘，超长的逐个等用户确认。
//!
//! 一次选择多个文件时，用[`ImportBatch`] 记进度、取消数与失败原因，收尾时一次性
//! 在状态栏交代；单篇超长的确认框走 [`crate::app::ConfirmAction::TruncatedImport`]。

use std::collections::VecDeque;
use std::path::PathBuf;

use gpui_kit::*;

use crate::app::{AppView, ConfirmAction};
use crate::article::PendingImport;

/// 一批正在导入的文件：普通文件直接落盘，超长的逐个等用户确认。
#[derive(Default)]
pub(crate) struct ImportBatch {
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

impl ImportBatch {
    /// 取走正在等确认的那一篇 (确认按上限保留时用)。
    pub(crate) fn take_pending(&mut self) -> Option<PendingImport> {
        self.pending.take()
    }

    /// 放弃正在等确认的那一篇：计入「取消」数。
    pub(crate) fn cancel_pending(&mut self) -> bool {
        if self.pending.take().is_some() {
            self.cancelled += 1;
            true
        } else {
            false
        }
    }
}

impl AppView {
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
    pub(crate) fn continue_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
    pub(crate) fn save_import(&mut self, pending: PendingImport) {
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
}
