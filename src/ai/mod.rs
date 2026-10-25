//! 调用 OpenAI 兼容的 `chat/completions` 接口，按字表与提示词生成练习文章。
//!
//! 配置由「设置 → AI 配置」管理 (一个配置对应一个接口地址与 API Key)，生成时在
//! 「文章 → AI 生成」里挑选。协议按 OpenAI 那份写 (Bearer 鉴权、`messages`、
//! `choices[0].message.content`)，不对服务商做任何特判；请求体里那几个「可以不发」
//! 的字段被 400/422 顶回来时会自动摘掉重发一次。

use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

use crate::config::{AiProvider, CoverageMode, ReasoningEffort};

/// 重试退避基数：第 n 次重试等 800ms × 2^(n-1)，通过 `attempt.min(2)` 封顶到 3.2 秒。
const RETRY_BACKOFF_MS: u64 = 800;

/// 流式响应与普通响应的总字节上限：生成一篇文章远用不到这么多，
/// 超过就当上游异常，别让它无限往内存里灌。
const MAX_REPLY_BYTES: u64 = 8 * 1024 * 1024;

/// 所有 AI 请求共用的 HTTP agent。
///
/// 根证书显式走系统证书库 (`RootCerts::PlatformVerifier`)：`rustls` 特性默认带的
/// webpki-roots 只认 Mozilla 内置根，自签证书或企业 MITM 代理会握手失败。共享一个
/// agent 也让多次请求复用连接池。
static HTTP: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .new_agent()
});

fn http() -> &'static ureq::Agent {
    &HTTP
}

/// 用户点了「取消」：与网络失败区分开，界面据此显示「已取消」而不是报错。
#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("已取消生成")
    }
}

impl std::error::Error for Cancelled {}

fn cancelled() -> anyhow::Error {
    anyhow::Error::new(Cancelled)
}

/// 一次生成请求。
#[derive(Clone, Debug)]
pub struct Request {
    /// 目标字词，按重要性排列。
    pub units: Vec<String>,
    pub topic: String,
    pub coverage: CoverageMode,
    pub effort: ReasoningEffort,
    /// 用户可编辑的提示词模板，含 `{{主题}}` 这类占位符。
    pub prompt: String,
}

/// 生成结果。
#[derive(Clone, Debug)]
pub struct GeneratedArticle {
    pub title: String,
    pub content: String,
}

/// 把提示词模板里的占位符换成实际内容；模板里没有的必需项追加在后面。
pub fn build_prompt(req: &Request) -> String {
    let units = req.units.join(" ");
    let topic = if req.topic.trim().is_empty() {
        "自定".to_string()
    } else {
        req.topic.trim().to_string()
    };
    let mut prompt = req.prompt.clone();
    let has_units = prompt.contains("{{目标字词}}");
    let has_coverage = prompt.contains("{{覆盖要求}}");
    prompt = prompt
        .replace("{{主题}}", &topic)
        .replace("{{目标字词}}", &units)
        .replace("{{覆盖要求}}", req.coverage.instruction())
        .replace("{{思考强度}}", req.effort.label());
    if !has_units && !units.is_empty() {
        prompt.push_str(&format!("\n\n必须用上这些目标字词：{units}"));
    }
    if !has_coverage {
        prompt.push_str(&format!("\n覆盖要求：{}", req.coverage.instruction()));
    }
    prompt
}

/// 系统消息：约束输出格式，别让模型多说废话。
fn system_message() -> &'static str {
    "你是一位中文打字练习文章的写作助手。你写的文章会被逐字输入到跟打器里练习，\
     所以文字必须自然、通顺、有实际意义，绝不能是词与字的堆砌。\
     只输出一个 JSON 对象，不要 Markdown 代码块，不要解释：\
     {\"title\": \"不超过 16 字的标题\", \"content\": \"正文，段落之间用 \\n 分隔\"}"
}

/// 生成请求体。
fn generate_body(model: &str, req: &Request) -> Value {
    let mut body = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system_message()},
            {"role": "user", "content": build_prompt(req)},
        ],
        "temperature": 1.0,
        "stream": true,
        "response_format": {"type": "json_object"},
    });
    if req.effort.thinking_off() {
        body["thinking"] = json!({"type": "disabled"});
    } else if let Some(effort) = req.effort.value() {
        body["reasoning_effort"] = json!(effort);
    }
    body
}

/// 向接口发起一次生成请求。
pub fn generate(
    provider: &AiProvider,
    model: &str,
    req: &Request,
    cancel: &AtomicBool,
) -> Result<GeneratedArticle> {
    if provider.api_key.trim().is_empty() {
        bail!("这份 AI 配置还没有 API Key");
    }
    let model = model.trim();
    if model.is_empty() {
        bail!("还没有选择模型");
    }
    if req.units.is_empty() {
        bail!("目标字词不能为空");
    }
    let body = generate_body(model, req);
    let content = post_chat(
        provider,
        &body,
        &["response_format", "reasoning_effort", "thinking"],
        cancel,
    )?;
    parse_generated(&content)
}

/// 在独立线程里生成文章；`cancel` 置位后最多 100ms 就返回 [`Cancelled`]。
///
/// 生成请求默认开启流式输出：worker 每读到一行 SSE 都会检查取消标记，取消后
/// 丢弃响应读取器就断开了连接，服务端通常会随之停止生成。接不上流式的服务会
/// 退到非流式回退，那种请求没法从外面打断，只能等它自己结束。
pub fn generate_cancellable(
    provider: AiProvider,
    model: String,
    req: Request,
    cancel: Arc<AtomicBool>,
) -> Result<GeneratedArticle> {
    let (sender, receiver) = std::sync::mpsc::channel();
    let worker_cancel = cancel.clone();
    std::thread::spawn(move || {
        let _ = sender.send(generate(&provider, &model, &req, &worker_cancel));
    });
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        match receiver.recv_timeout(Duration::from_millis(100)) {
            Ok(result) => return result,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => bail!("生成线程意外退出"),
        }
    }
}

/// 取接口的模型名单：`GET /models`，能拿到名单就说明地址与 Key 可用。
pub fn fetch_models(provider: &AiProvider) -> Result<Vec<String>> {
    if provider.api_key.trim().is_empty() {
        bail!("API Key 不能为空");
    }
    let url = provider.models_endpoint();
    let mut resp = http()
        .get(&url)
        .header(
            "Authorization",
            &format!("Bearer {}", provider.api_key.trim()),
        )
        .header("Accept", "application/json")
        .config()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .call()
        .map_err(|err| anyhow!("请求 {url} 失败: {err}"))?;
    let status = resp.status().as_u16();
    let text = resp
        .body_mut()
        .read_to_string()
        .context("读取接口响应失败")?;
    if !(200..300).contains(&status) {
        let detail = extract_error_message(&text).unwrap_or_else(|| truncate(&text, 300));
        bail!("{}", describe_status(status, &detail));
    }
    parse_models(&text)
}

/// 解析 `GET /models` 的响应：认 `data` 数组，每项取 `id`、缺了再取 `name`。
pub fn parse_models(text: &str) -> Result<Vec<String>> {
    let value: Value = serde_json::from_str(text)
        .with_context(|| format!("响应不是合法 JSON: {}", truncate(text, 200)))?;
    let items = value
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| value.as_array())
        .ok_or_else(|| anyhow!("响应里没有模型列表 (data): {}", truncate(text, 200)))?;
    let mut out: Vec<String> = Vec::new();
    for item in items {
        let name = item
            .as_str()
            .or_else(|| item.get("id").and_then(Value::as_str))
            .or_else(|| item.get("name").and_then(Value::as_str));
        let Some(name) = name.map(str::trim).filter(|name| !name.is_empty()) else {
            continue;
        };
        if !out.iter().any(|seen| seen == name) {
            out.push(name.to_string());
        }
    }
    if out.is_empty() {
        bail!("接口没有返回任何模型");
    }
    Ok(out)
}

/// 发送 chat/completions 请求，返回模型产出的正文内容。
///
/// 默认走流式：每个数据块到达时都检查取消标记，取消就丢弃连接。服务端不接受
/// 某个可选字段 (400/422) 时逐级退让：先摘掉可选字段，仍然失败再关掉流式，
/// 所以支持流式的服务不会被一个 `response_format` 顶回非流式。
fn post_chat(
    provider: &AiProvider,
    body: &Value,
    droppable: &[&str],
    cancel: &AtomicBool,
) -> Result<String> {
    let url = provider.chat_endpoint();
    let mut last_error: Option<anyhow::Error> = None;
    let mut stage = 0u8;
    for attempt in 0..4u32 {
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        if attempt > 0 {
            sleep_cancellable(
                cancel,
                Duration::from_millis(RETRY_BACKOFF_MS * (1 << attempt.min(2))),
            )?;
        }
        let payload = chat_payload(body, droppable, stage)?;
        let mut resp = match http()
            .post(&url)
            .header(
                "Authorization",
                &format!("Bearer {}", provider.api_key.trim()),
            )
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .config()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(180)))
            .build()
            .send(payload.as_str())
        {
            Ok(resp) => resp,
            Err(err) => {
                let message = anyhow!("请求 {url} 失败: {err}");
                if !is_retryable_transport(&err) {
                    return Err(message);
                }
                last_error = Some(message);
                continue;
            }
        };
        let status = resp.status().as_u16();
        if (200..300).contains(&status) {
            let is_stream = resp
                .headers()
                .get("content-type")
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| value.to_ascii_lowercase().contains("text/event-stream"));
            if is_stream {
                let reader = resp
                    .body_mut()
                    .with_config()
                    .limit(MAX_REPLY_BYTES)
                    .reader();
                return collect_stream(BufReader::new(reader), cancel);
            }
            let text = resp
                .body_mut()
                .with_config()
                .limit(MAX_REPLY_BYTES)
                .read_to_string()
                .context("读取接口响应失败")?;
            return extract_content(&text);
        }
        let text = resp
            .body_mut()
            .with_config()
            .limit(MAX_REPLY_BYTES)
            .read_to_string()
            .unwrap_or_default();
        let detail = extract_error_message(&text).unwrap_or_else(|| truncate(&text, 300));
        let err = anyhow!("{}", describe_status(status, &detail));
        if matches!(status, 400 | 422) && stage < 2 {
            stage += 1;
            last_error = Some(err);
            continue;
        }
        if status == 429 || status >= 500 {
            last_error = Some(err);
            continue;
        }
        return Err(err);
    }
    Err(last_error.unwrap_or_else(|| anyhow!("请求接口失败")))
}

/// 按退让级别拼请求体：0 原样；1 摘掉可选字段 (保留流式)；2 再关掉流式。
fn chat_payload(body: &Value, droppable: &[&str], stage: u8) -> Result<String> {
    match stage {
        0 => Ok(serde_json::to_string(body)?),
        1 => Ok(serde_json::to_string(&without_fields(body, droppable))?),
        _ => {
            let mut fields: Vec<&str> = droppable.to_vec();
            fields.push("stream");
            Ok(serde_json::to_string(&without_fields(body, &fields))?)
        }
    }
}

/// 这个传输错误值不值得重试：只有超时、连接中断与协议截断可以重试。
///
/// DNS 失败、TLS 握手失败、连接被拒、地址非法这些不会自愈，首错即报 —— 否则
/// 一次拼错地址要白白重试四次、拖到几分钟才给用户提示。
fn is_retryable_transport(error: &ureq::Error) -> bool {
    match error {
        ureq::Error::Timeout(_) | ureq::Error::Protocol(_) | ureq::Error::ConnectionFailed => true,
        ureq::Error::Io(error) => matches!(
            error.kind(),
            std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::TimedOut
                | std::io::ErrorKind::WouldBlock
                | std::io::ErrorKind::UnexpectedEof
        ),
        _ => false,
    }
}

/// 读流式响应，把各数据块的 `delta.content` 拼成完整内容。
///
/// 每读一行先看取消标记：置位就返回 [`Cancelled`]，读取器随栈帧一起 drop，
/// 连接随之断开。只认 OpenAI 的 `data: {...}` / `data: [DONE]` 形态，
/// 注释行 (`: keep-alive`) 与别的事件字段直接跳过。
fn collect_stream(mut reader: impl BufRead, cancel: &AtomicBool) -> Result<String> {
    let mut content = String::new();
    let mut line = String::new();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        line.clear();
        let read = reader.read_line(&mut line).context("读取流式响应失败")?;
        if read == 0 {
            break;
        }
        let Some(data) = line.trim_end().strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data.is_empty() {
            continue;
        }
        if data == "[DONE]" {
            break;
        }
        let value: Value = serde_json::from_str(data)
            .with_context(|| format!("流式响应不是合法 JSON: {}", truncate(data, 200)))?;
        if let Some(error) = value.get("error") {
            let detail = error
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| truncate(data, 300));
            bail!("接口流式返回错误：{detail}");
        }
        if let Some(delta) = value
            .pointer("/choices/0/delta/content")
            .and_then(Value::as_str)
        {
            content.push_str(delta);
        }
    }
    Ok(content)
}

/// 可被取消的 sleep：每 50ms 看一次标记。
fn sleep_cancellable(cancel: &AtomicBool, duration: Duration) -> Result<()> {
    let started = std::time::Instant::now();
    loop {
        let elapsed = started.elapsed();
        if elapsed >= duration {
            return Ok(());
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        std::thread::sleep((duration - elapsed).min(Duration::from_millis(50)));
    }
}

fn without_fields(body: &Value, fields: &[&str]) -> Value {
    let mut trimmed = body.clone();
    if let Some(obj) = trimmed.as_object_mut() {
        for field in fields {
            obj.remove(*field);
        }
    }
    trimmed
}

fn describe_status(status: u16, detail: &str) -> String {
    let hint = match status {
        400 => "请求格式有问题 (也可能是不支持某个可选参数)",
        401 => "API Key 无效或已失效",
        402 => "账户余额不足",
        403 => "该 Key 无权访问此模型",
        404 => "路径不存在，检查地址是不是少写了 /v1 或服务商要求的路径前缀",
        422 => "请求参数不被接受",
        429 => "请求过于频繁或额度不足",
        500..=599 => "服务端临时故障",
        _ => "接口返回异常",
    };
    format!("接口返回 {status} ({hint})：{detail}")
}

fn extract_error_message(text: &str) -> Option<String> {
    let value: Value = serde_json::from_str(text).ok()?;
    let msg = value
        .get("error")
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .or_else(|| value.get("message").and_then(Value::as_str))?;
    Some(msg.to_string())
}

fn extract_content(text: &str) -> Result<String> {
    let value: Value = serde_json::from_str(text)
        .with_context(|| format!("响应不是合法 JSON: {}", truncate(text, 200)))?;
    let content = value
        .get("choices")
        .and_then(|choices| choices.get(0))
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
        .ok_or_else(|| {
            anyhow!(
                "响应里没有 choices[0].message.content: {}",
                truncate(text, 200)
            )
        })?;
    Ok(content.to_string())
}

/// 解析模型返回的 JSON；若模型多说了话，退化成「整段当正文」。
pub fn parse_generated(raw: &str) -> Result<GeneratedArticle> {
    let trimmed = strip_code_fence(raw.trim());
    if let Ok(value) = serde_json::from_str::<Value>(&trimmed) {
        let title = value
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        let content = value
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        if !content.is_empty() {
            return Ok(GeneratedArticle {
                title: if title.is_empty() {
                    fallback_title(&content)
                } else {
                    title
                },
                content,
            });
        }
    }
    if trimmed.is_empty() {
        bail!("接口返回了空内容");
    }
    Ok(GeneratedArticle {
        title: fallback_title(&trimmed),
        content: trimmed,
    })
}

fn strip_code_fence(text: &str) -> String {
    let text = text.trim();
    let text = text
        .strip_prefix("```json")
        .or_else(|| text.strip_prefix("```JSON"))
        .or_else(|| text.strip_prefix("```"))
        .unwrap_or(text);
    text.strip_suffix("```").unwrap_or(text).trim().to_string()
}

fn fallback_title(content: &str) -> String {
    let head: String = content
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .take(12)
        .collect();
    if head.is_empty() {
        "AI 练习".into()
    } else {
        head
    }
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let head: String = text.chars().take(max).collect();
    format!("{head}…")
}

/// 从一段文字里提取练习用的字/词表：按空白、逗号、顿号、分号等分隔。
pub fn parse_units(text: &str, keep_phrases: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for token in text.split(|ch: char| {
        ch.is_whitespace() || matches!(ch, ',' | '，' | '、' | ';' | '；' | '|' | '/')
    }) {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        if keep_phrases {
            if seen.insert(token.to_string()) {
                out.push(token.to_string());
            }
        } else {
            for ch in token.chars().filter(|ch| !ch.is_whitespace()) {
                let unit = ch.to_string();
                if seen.insert(unit.clone()) {
                    out.push(unit);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(prompt: &str) -> Request {
        Request {
            units: vec!["工".into(), "期".into()],
            topic: "春天".into(),
            coverage: CoverageMode::Preferred,
            effort: ReasoningEffort::Default,
            prompt: prompt.into(),
        }
    }

    #[test]
    fn prompt_placeholders_are_replaced() {
        let prompt = build_prompt(&request(
            "主题是 {{主题}}，字词：{{目标字词}}。{{覆盖要求}}",
        ));
        assert!(prompt.contains("主题是 春天"));
        assert!(prompt.contains("字词：工 期"));
        assert!(prompt.contains("尽量"));
        assert!(!prompt.contains("{{"));
    }

    #[test]
    fn missing_placeholders_get_appended() {
        let prompt = build_prompt(&request("写一篇文章。"));
        assert!(prompt.contains("写一篇文章。"));
        assert!(prompt.contains("目标字词：工 期"));
        assert!(prompt.contains("覆盖要求"));
    }

    /// `/models` 的两种常见形态：`data` 数组里字符串与 `{id}` / `{name}` 混排，
    /// 重复项只留第一次出现的。
    #[test]
    fn parses_and_dedupes_the_model_list() {
        let models = parse_models(
            r#"{"data":["alpha",{"id":"beta"},{"name":"gamma"},{"id":"alpha"},{"id":" "}]}"#,
        )
        .unwrap();
        assert_eq!(models, vec!["alpha", "beta", "gamma"]);
    }

    #[test]
    fn parses_json_payload() {
        let got = parse_generated(r#"{"title":"春日","content":"第一段\n第二段"}"#).unwrap();
        assert_eq!(got.title, "春日");
        assert_eq!(got.content, "第一段\n第二段");
    }

    #[test]
    fn parses_fenced_json() {
        let got = parse_generated("```json\n{\"title\":\"t\",\"content\":\"abc\"}\n```").unwrap();
        assert_eq!(got.title, "t");
        assert_eq!(got.content, "abc");
    }

    #[test]
    fn falls_back_to_plain_text() {
        let got = parse_generated("这是一段没有 JSON 的正文。").unwrap();
        assert_eq!(got.content, "这是一段没有 JSON 的正文。");
    }

    /// 取消标记已置位时，退避 sleep 立即返回 `Cancelled`，不再空等。
    #[test]
    fn cancellation_short_circuits_the_backoff() {
        let cancel = AtomicBool::new(true);
        let error = sleep_cancellable(&cancel, Duration::from_secs(30)).unwrap_err();
        assert!(error.downcast_ref::<Cancelled>().is_some());
    }

    /// 流式响应的 `delta.content` 逐个拼起来，`[DONE]` 结束；拼出来的 JSON
    /// 仍然是完整可解析的一篇。
    #[test]
    fn stream_accumulates_delta_content_until_done() {
        let body = r#"data: {"choices":[{"delta":{"content":"{\"title\""}}]}
data: {"choices":[{"delta":{"content":":\"春日\",\"content\":\"正文\"}"}}]}
data: [DONE]
"#;
        let cancel = AtomicBool::new(false);
        let content = collect_stream(BufReader::new(body.as_bytes()), &cancel).unwrap();
        assert_eq!(content, r#"{"title":"春日","content":"正文"}"#);
        let article = parse_generated(&content).unwrap();
        assert_eq!(article.title, "春日");
        assert_eq!(article.content, "正文");
    }

    /// 取消后不再读下一行：读到的内容随 `Cancelled` 一起丢弃。
    #[test]
    fn stream_stops_when_cancelled() {
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"甲\"}}]}\n";
        let cancel = AtomicBool::new(true);
        let error = collect_stream(BufReader::new(body.as_bytes()), &cancel).unwrap_err();
        assert!(error.downcast_ref::<Cancelled>().is_some());
    }

    /// 流里夹带的错误对象要原样报出来，别当成空内容。
    #[test]
    fn stream_surfaces_error_payloads() {
        let body = "data: {\"error\":{\"message\":\"quota exceeded\"}}\n";
        let cancel = AtomicBool::new(false);
        let error = collect_stream(BufReader::new(body.as_bytes()), &cancel).unwrap_err();
        assert!(error.to_string().contains("quota exceeded"), "{error}");
    }

    /// 只重试会自愈的传输错误：超时 / 连接中断 / 协议截断可以，DNS、TLS、
    /// 连接被拒一律首错即报。
    #[test]
    fn only_transient_transport_errors_are_retried() {
        use std::io::ErrorKind;
        for kind in [
            ErrorKind::ConnectionReset,
            ErrorKind::ConnectionAborted,
            ErrorKind::BrokenPipe,
            ErrorKind::TimedOut,
            ErrorKind::UnexpectedEof,
        ] {
            assert!(
                is_retryable_transport(&ureq::Error::Io(std::io::Error::from(kind))),
                "{kind:?} 应当重试"
            );
        }
        for kind in [
            ErrorKind::ConnectionRefused,
            ErrorKind::AddrNotAvailable,
            ErrorKind::PermissionDenied,
            ErrorKind::InvalidData,
        ] {
            assert!(
                !is_retryable_transport(&ureq::Error::Io(std::io::Error::from(kind))),
                "{kind:?} 不该重试"
            );
        }
        assert!(!is_retryable_transport(&ureq::Error::HostNotFound));
        assert!(is_retryable_transport(&ureq::Error::ConnectionFailed));
    }

    /// 400/422 时先摘可选字段、保留流式；还不行才关掉流式。
    #[test]
    fn chat_payload_gives_up_streaming_last() {
        let body = json!({
            "model": "m",
            "stream": true,
            "response_format": {"type": "json_object"},
        });
        let stage = |stage| -> Value {
            serde_json::from_str(&chat_payload(&body, &["response_format"], stage).unwrap())
                .unwrap()
        };
        assert_eq!(stage(0)["stream"], json!(true));
        assert!(stage(1)["response_format"].is_null(), "第一级先摘可选字段");
        assert_eq!(stage(1)["stream"], json!(true), "流式保留");
        assert!(stage(2)["stream"].is_null(), "第二级才关掉流式");
        assert!(stage(2)["response_format"].is_null());
    }

    #[test]
    fn units_split_on_punctuation_and_whitespace() {
        let units = parse_units("工 期，式、恭恭敬敬/aa", false);
        assert_eq!(units.len(), 6);
        assert_eq!(units[0], "工");
        let phrases = parse_units("工期 式 恭恭敬敬", true);
        assert_eq!(phrases, vec!["工期", "式", "恭恭敬敬"]);
    }
}
