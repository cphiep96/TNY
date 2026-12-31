//! Kết nối mô hình AI. Hỗ trợ hai giao thức: Anthropic Messages (qua SDK chính thức) và
//! Chat Completions tương thích OpenAI (OpenRouter, vLLM, Ollama, LiteLLM, Azure…).
//!
//! Lịch sử trò chuyện giữ nguyên dạng JSON của giao thức đang dùng; xem [`Llm::engine`].

use crate::{
    App,
    auth::Auth,
    db::{Actor, Ctx, new_id},
    error::{Error, Result, bad},
    net, ops, query,
    tenants::Info,
    tools::TOOLS,
};
use anthropic::{Client, types::beta::messages::*};
use axum::{Json, extract::State};
use futures::StreamExt;
use rusqlite::params;
use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::time::Duration;
use tny_shared::*;
use tokio::sync::mpsc;

const SETTING: &str = "llm";
pub const STOPPED: &str = "Đã dừng theo yêu cầu.";
const CHECK: &str = "Hãy báo quản trị viên kiểm tra mục Mô hình AI trong trang Quản trị hệ thống.";

#[derive(Clone)]
enum Backend {
    Anthropic(Client),
    OpenAi(reqwest::Client),
}

#[derive(Clone)]
pub struct Llm {
    /// Khác với bản trả cho trình duyệt, `api_key` ở đây là khóa thật.
    cfg: LlmConfig,
    backend: Backend,
    /// Cấu hình lưu trên web (`true`) hay lấy từ biến môi trường.
    saved: bool,
    /// Gọi thẳng API Anthropic, nên dùng được bộ đệm prompt, mức suy luận… Cổng trung gian thường từ chối các trường này.
    direct: bool,
}

pub struct Call {
    pub id: String,
    pub name: String,
    /// `Err` khi mô hình đưa tham số không phải JSON hợp lệ.
    pub input: Result<Value, String>,
}

/// Một lượt trả lời của mô hình.
pub struct Turn {
    /// Tin nhắn nối vào lịch sử; `None` khi mô hình không nói gì.
    pub message: Option<Value>,
    pub calls: Vec<Call>,
    /// Máy chủ tạm ngắt giữa lượt: gửi lại để làm tiếp.
    pub paused: bool,
}

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

impl Llm {
    /// Cấu hình lưu trong cơ sở dữ liệu, nếu không có thì lấy từ biến môi trường.
    pub fn load(c: &Ctx, tenant: &Info) -> Option<Self> {
        let saved = query::setting(c, SETTING).ok().flatten().and_then(|s| serde_json::from_str::<LlmConfig>(&s).ok());
        let r = match saved {
            Some(cfg) => Self::build(cfg, true, tenant.guarded),
            None if tenant.no_env_ai => return None,
            None => Self::from_env()?,
        };
        r.map_err(|e| tracing::error!("cấu hình AI không dùng được: {}", e.message())).ok()
    }

    fn from_env() -> Option<Result<Self>> {
        let home = env("USERPROFILE").or_else(|| env("HOME")).map(std::path::PathBuf::from);
        let configured = home.is_some_and(|h| h.join(".config/anthropic").exists())
            || ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_PROFILE", "ANTHROPIC_FEDERATION_RULE_ID"].iter().any(|k| env(k).is_some());
        if !configured {
            return None;
        }
        let cfg = LlmConfig {
            protocol: LlmProtocol::Anthropic,
            base_url: env("ANTHROPIC_BASE_URL").unwrap_or_default(),
            model: env("TNY_AI_MODEL").unwrap_or_else(|| "claude-opus-5-6".into()),
            api_key: env("ANTHROPIC_API_KEY"),
        };
        Some(match Client::from_env() {
            Ok(client) => Ok(Self { direct: is_anthropic(&cfg.base_url), cfg, backend: Backend::Anthropic(client), saved: false }),
            Err(e) => bad(format!("Biến môi trường cho Anthropic không hợp lệ: {e}")),
        })
    }

    fn build(cfg: LlmConfig, saved: bool, guarded: bool) -> Result<Self> {
        if guarded && !cfg.base_url.is_empty() && net::check(&cfg.base_url).is_err() {
            return bad(net::BLOCKED);
        }
        let key = cfg.api_key.clone().unwrap_or_default();
        let backend = match cfg.protocol {
            LlmProtocol::Anthropic => {
                let mut b = Client::builder().api_key(&key);
                if !cfg.base_url.is_empty() {
                    b = b.base_url(&cfg.base_url);
                    // SDK gửi khóa trong `authorization`; nhiều cổng trung gian chỉ đọc `x-api-key`.
                    if !is_anthropic(&cfg.base_url) && !key.is_empty() {
                        b = b.default_header("x-api-key", key.as_str());
                    }
                }
                if guarded {
                    b = b.http_client(net::Guarded::new().map_err(|e| anyhow::anyhow!("không khởi tạo được TLS: {e}"))?);
                }
                Backend::Anthropic(b.build().map_err(|e| Error::Bad(format!("Cấu hình không hợp lệ: {e}")))?)
            }
            LlmProtocol::Openai => Backend::OpenAi(
                net::client(reqwest::Client::builder(), guarded)
                    .connect_timeout(Duration::from_secs(15))
                    // Mô hình chạy trên máy nội bộ có thể nạp rất lâu trước khi ra chữ đầu tiên.
                    .read_timeout(Duration::from_secs(300))
                    // Không theo chuyển hướng để khóa API không bị gửi sang máy chủ khác.
                    .redirect(reqwest::redirect::Policy::none())
                    .build()?,
            ),
        };
        Ok(Self { direct: cfg.protocol == LlmProtocol::Anthropic && is_anthropic(&cfg.base_url), cfg, backend, saved })
    }

    /// Trỏ tới máy chủ Anthropic giả, coi như gọi thẳng.
    #[cfg(test)]
    pub fn fake(base_url: &str) -> Self {
        let client = Client::builder().api_key("test").base_url(base_url).no_proxy().max_retries(0).build().unwrap();
        let cfg = LlmConfig { protocol: LlmProtocol::Anthropic, base_url: base_url.into(), model: "claude-opus-5-6".into(), api_key: Some("test".into()) };
        Self { cfg, backend: Backend::Anthropic(client), saved: false, direct: true }
    }

    pub fn model(&self) -> &str {
        &self.cfg.model
    }

    /// Đổi mô hình hay nhà cung cấp thì lịch sử thô (khối suy luận, mã công cụ) không dùng lại được:
    /// cuộc trò chuyện cũ được dựng lại từ phần chữ.
    pub fn engine(&self) -> String {
        format!("{}|{}|{}", self.cfg.protocol.as_str(), self.cfg.base_url, self.cfg.model)
    }

    /// Dựng lịch sử từ các tin nhắn đã hiển thị. Hai giao thức có chung dạng cho tin nhắn chữ.
    pub fn rebuild(items: &[ChatItem]) -> Vec<Value> {
        let mut out: Vec<Value> = vec![];
        for i in items {
            let (role, text) = match i {
                ChatItem::User { text } => ("user", text),
                ChatItem::Assistant { text } if !text.starts_with('⚠') && !text.trim().is_empty() => ("assistant", text),
                _ => continue,
            };
            if out.is_empty() && role == "assistant" {
                continue;
            }
            match out.last_mut().filter(|m| m["role"] == role) {
                Some(m) => m["content"] = json!(format!("{}\n\n{text}", m["content"].as_str().unwrap_or_default())),
                None => out.push(json!({ "role": role, "content": text })),
            }
        }
        out
    }

    /// Kết quả công cụ, dưới dạng các tin nhắn nối vào lịch sử.
    pub fn results(&self, results: Vec<(String, Result<String, String>)>) -> Vec<Value> {
        match self.backend {
            Backend::Anthropic(_) => {
                let blocks: Vec<Value> = results
                    .into_iter()
                    .map(|(id, r)| {
                        let (ok, text) = r.map_or_else(|e| (false, e), |v| (true, v));
                        json!({ "type": "tool_result", "tool_use_id": id, "content": text, "is_error": !ok })
                    })
                    .collect();
                vec![json!({ "role": "user", "content": blocks })]
            }
            Backend::OpenAi(_) => results
                .into_iter()
                .map(|(id, r)| json!({ "role": "tool", "tool_call_id": id, "content": r.unwrap_or_else(|e| format!("Lỗi: {e}")) }))
                .collect(),
        }
    }

    /// Gọi mô hình một lượt. Chữ được gửi dần qua `tx` và gom vào `shown`; `tx` đóng nghĩa là người dùng đã dừng.
    pub async fn turn(&self, system: &str, history: &[Value], tools: bool, tx: &mpsc::Sender<ChatEvent>, shown: &mut String) -> Result<Turn, String> {
        match &self.backend {
            Backend::Anthropic(c) => self.turn_anthropic(c, system, history, tools, tx, shown).await,
            Backend::OpenAi(c) => {
                let mut messages = vec![json!({ "role": "system", "content": system })];
                messages.extend_from_slice(history);
                let mut body = json!({ "model": self.cfg.model, "messages": messages, "stream": true });
                if tools {
                    body["tools"] = TOOLS
                        .iter()
                        .map(|t| json!({ "type": "function", "function": { "name": t.name, "description": t.description, "parameters": t.schema } }))
                        .collect();
                }
                self.turn_openai(c, &body, tx, shown).await.map_err(|(_, m)| m)
            }
        }
    }

    // ── Anthropic ───────────────────────────────────────────────────

    fn params(&self, system: &str, messages: Vec<BetaMessageParam>, max_tokens: i64) -> MessageCreateParams {
        let p = MessageCreateParams::new(self.cfg.model.as_str(), messages, max_tokens).system(system);
        let m = self.cfg.model.as_str();
        if self.direct && ["claude-fable-5", "claude-opus-5", "claude-sonnet-5-5", "claude-sonnet-5-6"].iter().any(|k| m.starts_with(k)) {
            // Nếu bộ lọc an toàn từ chối nhầm, API tự chuyển sang mô hình dự phòng trong cùng yêu cầu.
            return p.add_beta("server-side-fallback-2026-07-01").fallbacks(BetaFallbacksParam::Default);
        }
        p
    }

    /// Mức suy luận: các mô hình đời 4.5 trở về trước không nhận tham số này.
    fn effort(&self, level: BetaEffortLevel) -> Option<BetaOutputConfig> {
        let old = ["claude-3", "claude-haiku-4", "claude-sonnet-4-5", "claude-sonnet-4-2", "claude-opus-4-1", "claude-opus-4-2"];
        (self.direct && !old.iter().any(|k| self.cfg.model.starts_with(k))).then(|| BetaOutputConfig::new().effort(level))
    }

    async fn turn_anthropic(&self, client: &Client, system: &str, history: &[Value], tools: bool, tx: &mpsc::Sender<ChatEvent>, shown: &mut String) -> Result<Turn, String> {
        let messages = history.iter().cloned().map(BetaMessageParam::try_from).collect::<Result<Vec<_>, _>>().map_err(|e| {
            tracing::error!("lịch sử trò chuyện hỏng: {e}");
            "Không đọc được cuộc trò chuyện này. Hãy mở cuộc trò chuyện mới.".to_owned()
        })?;
        let mut params = self.params(system, messages, if self.direct { 64_000 } else { 16_000 });
        if self.direct {
            params = params.cache_control(BetaCacheControl::ephemeral());
        }
        if let Some(o) = self.effort(BetaEffortLevel::Medium) {
            params = params.output_config(o);
        }
        if tools {
            for t in TOOLS.iter() {
                let schema = BetaToolInputSchema::try_from(t.schema.clone()).expect("schema công cụ hợp lệ");
                let mut tool = BetaTool::new(t.name, schema).description(t.description.to_owned());
                if self.direct {
                    tool = tool.eager_input_streaming(true);
                }
                params = params.add_tool(tool);
            }
        }
        // Ngắt ngay khi người dùng dừng, kể cả lúc mô hình đang suy luận chưa ra chữ nào.
        let mut stream = tokio::select! {
            s = client.beta().messages().create_stream(params).accumulate() => s.map_err(|e| explain(&e.into()))?,
            () = tx.closed() => return Err(STOPPED.into()),
        };
        loop {
            let next = tokio::select! {
                e = stream.try_next() => e.map_err(|e| explain(&e.into()))?,
                () = tx.closed() => return Err(STOPPED.into()),
            };
            let Some(event) = next else { break };
            if let Some(delta) = event.text_delta() {
                shown.push_str(delta);
                let _ = tx.send(ChatEvent::Text { delta: delta.to_owned() }).await;
            }
        }
        let mut reply = stream.final_message().await.map_err(|e| explain(&e.into()))?;
        clean(&mut reply);
        let calls: Vec<Call> = match &reply.stop_reason {
            Some(BetaStopReason::ToolUse) => reply
                .tool_uses()
                .map(|c| Call { id: c.id.clone(), name: c.name.clone(), input: c.parse_input::<Value>().map_err(|e| e.to_string()) })
                .collect(),
            Some(BetaStopReason::EndTurn | BetaStopReason::PauseTurn) => vec![],
            Some(BetaStopReason::Refusal) => return Err("Trợ lý không thể hỗ trợ yêu cầu này. Hãy thử diễn đạt lại.".into()),
            Some(BetaStopReason::MaxTokens) => return Err(TOO_LONG.into()),
            other => {
                tracing::warn!("AI dừng bất thường: {other:?}");
                return Err("Trợ lý dừng giữa chừng. Hãy thử lại.".into());
            }
        };
        let paused = matches!(reply.stop_reason, Some(BetaStopReason::PauseTurn));
        let message = (!reply.content.is_empty()).then(|| serde_json::to_value(BetaMessageParam::from(reply))).transpose().map_err(|e| e.to_string())?;
        Ok(Turn { message, calls, paused })
    }

    // ── Tương thích OpenAI ──────────────────────────────────────────

    /// Lỗi kèm mã HTTP (0 nếu không phải lỗi HTTP) để nơi gọi biết có nên thử cách khác không.
    async fn turn_openai(&self, client: &reqwest::Client, body: &Value, tx: &mpsc::Sender<ChatEvent>, shown: &mut String) -> Result<Turn, (u16, String)> {
        let url = format!("{}/chat/completions", self.cfg.base_url);
        let mut req = client.post(&url).json(body);
        if let Some(k) = self.cfg.api_key.as_deref().filter(|k| !k.is_empty()) {
            req = req.bearer_auth(k);
            if reqwest::Url::parse(&url).is_ok_and(|u| u.host_str().is_some_and(|h| h.ends_with(".azure.com"))) {
                req = req.header("api-key", k);
            }
        }
        let net = |e: reqwest::Error| {
            tracing::warn!("gọi AI lỗi: {}", e.without_url());
            (0, format!("Không kết nối được tới dịch vụ AI. {CHECK}"))
        };
        let res = tokio::select! {
            r = req.send() => r.map_err(net)?,
            () = tx.closed() => return Err((0, STOPPED.into())),
        };
        let status = res.status().as_u16();
        if !res.status().is_success() {
            let text: String = res.text().await.unwrap_or_default().chars().take(500).collect();
            tracing::warn!("dịch vụ AI trả {status}: {text}");
            return Err((status, explain_status(status)));
        }
        let mut bytes = res.bytes_stream();
        let (mut buf, mut calls, mut finish) = (Vec::<u8>::new(), Vec::<(String, String, String)>::new(), None::<String>);
        let mut think = ThinkFilter::default();
        'read: loop {
            let chunk = tokio::select! {
                c = bytes.next() => c,
                () = tx.closed() => return Err((0, STOPPED.into())),
            };
            let end = chunk.is_none();
            match chunk {
                Some(c) => buf.extend_from_slice(&c.map_err(net)?),
                // Dòng cuối có thể không kết thúc bằng xuống dòng.
                None => buf.push(b'\n'),
            }
            while let Some(i) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=i).collect();
                let line = String::from_utf8_lossy(&line);
                let Some(data) = line.trim().strip_prefix("data:").map(str::trim) else { continue };
                if data == "[DONE]" {
                    break 'read;
                }
                let Ok(v) = serde_json::from_str::<Value>(data) else { continue };
                if let Some(e) = v.get("error").filter(|e| !e.is_null()) {
                    tracing::warn!("dịch vụ AI báo lỗi giữa chừng: {e}");
                    return Err((0, "Dịch vụ AI báo lỗi giữa chừng. Hãy thử lại sau ít phút.".into()));
                }
                let choice = &v["choices"][0];
                if let Some(t) = choice["delta"]["content"].as_str() {
                    let t = think.push(t);
                    if !t.is_empty() {
                        shown.push_str(&t);
                        let _ = tx.send(ChatEvent::Text { delta: t }).await;
                    }
                }
                for c in choice["delta"]["tool_calls"].as_array().into_iter().flatten() {
                    let id = c["id"].as_str().filter(|s| !s.is_empty());
                    // Có máy chủ không gửi `index`: id mới nghĩa là lời gọi mới.
                    let i = c["index"].as_u64().map(|i| i as usize).unwrap_or_else(|| match id {
                        Some(id) => calls.iter().position(|c| c.0 == id).unwrap_or(calls.len()),
                        None => calls.len().saturating_sub(1),
                    });
                    if i >= 64 {
                        return Err((0, "Dịch vụ AI trả dữ liệu không hợp lệ.".into()));
                    }
                    if calls.len() <= i {
                        calls.resize_with(i + 1, Default::default);
                    }
                    if let Some(id) = id {
                        calls[i].0 = id.to_owned();
                    }
                    if let Some(n) = c["function"]["name"].as_str().filter(|n| !n.is_empty()) {
                        calls[i].1 = n.to_owned();
                    }
                    match &c["function"]["arguments"] {
                        Value::String(a) => calls[i].2.push_str(a),
                        // Ollama đời cũ gửi thẳng đối tượng thay vì chuỗi JSON.
                        a @ Value::Object(_) => calls[i].2 = a.to_string(),
                        _ => {}
                    }
                }
                if let Some(f) = choice["finish_reason"].as_str() {
                    finish = Some(f.to_owned());
                }
            }
            if end {
                break;
            }
        }
        match finish.as_deref() {
            Some("length") => return Err((0, TOO_LONG.into())),
            Some("content_filter") => return Err((0, "Trợ lý không thể hỗ trợ yêu cầu này. Hãy thử diễn đạt lại.".into())),
            None if shown.is_empty() && calls.is_empty() => return Err((0, format!("Dịch vụ AI không trả lời theo chuẩn OpenAI. {CHECK}"))),
            // Luồng đứt giữa chừng: tham số công cụ có thể bị cụt nên không được chạy.
            None if !calls.is_empty() => return Err((0, "Mất kết nối với dịch vụ AI khi đang trả lời. Hãy thử lại.".into())),
            _ => {}
        }
        calls.retain(|c| !c.1.is_empty());
        for c in &mut calls {
            if c.0.is_empty() {
                c.0 = format!("call_{}", new_id());
            }
            if c.2.trim().is_empty() {
                c.2 = "{}".into();
            }
        }
        let mut message = json!({ "role": "assistant", "content": shown.as_str() });
        if !calls.is_empty() {
            message["tool_calls"] = calls.iter().map(|(id, n, a)| json!({ "id": id, "type": "function", "function": { "name": n, "arguments": a } })).collect();
        }
        let message = (!shown.is_empty() || !calls.is_empty()).then_some(message);
        let calls = calls.into_iter().map(|(id, name, a)| Call { id, name, input: serde_json::from_str(&a).map_err(|e| e.to_string()) }).collect();
        Ok(Turn { message, calls, paused: false })
    }

    // ── Kết quả có cấu trúc ─────────────────────────────────────────

    pub async fn structured<T: DeserializeOwned + JsonSchema + Send + 'static>(&self, system: &str, prompt: String, hard: bool) -> Result<T> {
        let unusable = |e: String| {
            tracing::warn!("AI trả kết quả không dùng được: {e}");
            Error::Bad("AI chưa đưa ra được kết quả dùng được. Hãy thử lại.".into())
        };
        if let (Backend::Anthropic(client), true) = (&self.backend, self.direct) {
            let mut params = self.params(system, vec![BetaMessageParam::user(prompt)], 16_000);
            if let Some(o) = self.effort(if hard { BetaEffortLevel::Medium } else { BetaEffortLevel::Low }) {
                params = params.output_config(o);
            }
            let reply = client.beta().messages().parse::<T>(params).await.map_err(|e| Error::Bad(explain(&e.into())))?;
            return reply.parsed_output.map_err(|e| unusable(e.to_string()));
        }
        // Nơi khác: đưa schema vào lời nhắc, vì không phải máy chủ nào cũng ép được định dạng.
        let schema = serde_json::to_value(schemars::schema_for!(T))?;
        let prompt = format!("{prompt}\n\nChỉ trả về một đối tượng JSON hợp lệ theo JSON Schema sau, không kèm giải thích:\n{schema}");
        let history = [json!({ "role": "user", "content": prompt })];
        let (tx, mut rx) = mpsc::channel(64);
        let drain = tokio::spawn(async move { while rx.recv().await.is_some() {} });
        let mut text = String::new();
        let done = match &self.backend {
            Backend::OpenAi(c) => {
                let mut body = json!({ "model": self.cfg.model, "stream": true, "messages": [{ "role": "system", "content": system }, history[0]],
                    "response_format": { "type": "json_schema", "json_schema": { "name": "result", "schema": schema } } });
                match self.turn_openai(c, &body, &tx, &mut text).await {
                    // Máy chủ không hiểu `response_format`: bỏ đi rồi thử lại.
                    Err((400 | 422 | 501, _)) => {
                        body.as_object_mut().unwrap().remove("response_format");
                        self.turn_openai(c, &body, &tx, &mut text).await
                    }
                    r => r,
                }
                .map_err(|(_, m)| m)
            }
            Backend::Anthropic(_) => self.turn(system, &history, false, &tx, &mut text).await,
        };
        drop(tx);
        let _ = drain.await;
        done.map_err(Error::Bad)?;
        let json = text.find('{').zip(text.rfind('}')).filter(|(a, b)| a < b).map(|(a, b)| &text[a..=b]).ok_or_else(|| unusable("không có JSON".into()))?;
        serde_json::from_str(json).map_err(|e| unusable(e.to_string()))
    }
}

const TOO_LONG: &str = "Câu trả lời quá dài nên bị cắt. Hãy chia nhỏ yêu cầu.";

fn is_anthropic(base_url: &str) -> bool {
    base_url.is_empty() || reqwest::Url::parse(base_url).is_ok_and(|u| u.host_str() == Some("api.anthropic.com"))
}

/// Ẩn phần `<think>…</think>` mà nhiều mô hình mở viết ở đầu câu trả lời.
#[derive(Default)]
struct ThinkFilter {
    held: String,
    state: Think,
}

#[derive(Default, PartialEq)]
enum Think {
    #[default]
    Start,
    Inside,
    Done,
}

impl ThinkFilter {
    fn push(&mut self, t: &str) -> String {
        if self.state == Think::Done {
            return t.to_owned();
        }
        self.held.push_str(t);
        if self.state == Think::Start {
            let s = self.held.trim_start();
            if s.starts_with("<think>") {
                self.state = Think::Inside;
            } else if "<think>".starts_with(s) {
                return String::new();
            } else {
                self.state = Think::Done;
                return std::mem::take(&mut self.held);
            }
        }
        match self.held.find("</think>") {
            Some(i) => {
                self.state = Think::Done;
                self.held[i + "</think>".len()..].trim_start().to_owned()
            }
            None => String::new(),
        }
    }
}

fn explain_status(status: u16) -> String {
    match status {
        429 => "Dịch vụ AI đang quá tải lượt gọi hoặc đã hết hạn mức. Hãy thử lại sau một phút.".into(),
        401 | 403 => format!("Dịch vụ AI không chấp nhận khóa API. {CHECK}"),
        404 => format!("Dịch vụ AI không có mô hình hoặc địa chỉ này. {CHECK}"),
        300..=399 => format!("Địa chỉ dịch vụ AI bị chuyển hướng. {CHECK}"),
        400 | 422 => format!("Dịch vụ AI không nhận yêu cầu; mô hình có thể không hỗ trợ gọi công cụ. {CHECK}"),
        _ => "Dịch vụ AI báo lỗi. Hãy thử lại sau ít phút.".into(),
    }
}

fn explain(e: &anthropic::Error) -> String {
    use anthropic::{ApiErrorKind as K, error::RequestError};
    tracing::warn!("gọi AI lỗi: {e}");
    let kind = match e {
        anthropic::Error::Api(a) => Some(a.kind()),
        // Lỗi gửi giữa luồng SSE, ví dụ quá tải khi đang trả lời.
        anthropic::Error::Event(a) => Some(a.kind()),
        anthropic::Error::Request(RequestError::MissingCredentials { .. }) => Some(K::Authentication),
        _ => None,
    };
    match kind {
        Some(K::RateLimit) => explain_status(429),
        Some(K::Authentication | K::PermissionDenied) => explain_status(401),
        Some(K::NotFound) => explain_status(404),
        Some(_) => explain_status(500),
        None => format!("Không kết nối được tới dịch vụ AI. {CHECK}"),
    }
}

/// Khối suy luận và lời gọi công cụ trước khối `fallback` thuộc về mô hình đã từ chối: bỏ đi trước khi gửi lại.
fn clean(reply: &mut BetaMessage) {
    if let Some(cut) = reply.content.iter().rposition(|b| b.kind() == "fallback") {
        let mut i = 0;
        reply.content.retain(|b| {
            let keep = i >= cut || !matches!(b.kind(), "thinking" | "redacted_thinking" | "tool_use");
            i += 1;
            keep
        });
    }
    reply.content.retain(|b| !matches!(b, BetaContentBlock::Text(t) if t.text.is_empty()));
}

// ── Cấu hình cho quản trị hệ thống ──────────────────────────────────

fn status(llm: Option<&Llm>) -> LlmStatus {
    match llm {
        Some(l) => LlmStatus {
            key_hint: l.cfg.api_key.as_ref().filter(|k| k.chars().count() >= 12).map(|k| k.chars().skip(k.chars().count() - 4).collect()),
            config: LlmConfig { api_key: None, ..l.cfg.clone() },
            saved: l.saved,
            enabled: true,
        },
        None => LlmStatus {
            config: LlmConfig { protocol: LlmProtocol::Anthropic, base_url: String::new(), model: "claude-opus-5-6".into(), api_key: None },
            key_hint: None,
            saved: false,
            enabled: false,
        },
    }
}

/// Chuẩn hóa và kiểm tra cấu hình người dùng nhập; điền khóa cũ nếu được phép.
fn checked(mut cfg: LlmConfig, current: Option<&Llm>) -> Result<LlmConfig> {
    cfg.model = cfg.model.trim().to_owned();
    if cfg.model.is_empty() || cfg.model.len() > 200 {
        return bad("Hãy nhập tên mô hình, ví dụ claude-opus-5-6.");
    }
    let mut url = cfg.base_url.trim().trim_end_matches('/').to_owned();
    // Người dùng hay dán cả đường dẫn đầy đủ từ tài liệu.
    let tails: &[&str] = match cfg.protocol {
        LlmProtocol::Anthropic => &["/messages", "/v1"],
        LlmProtocol::Openai => &["/chat/completions"],
    };
    for t in tails {
        url = url.strip_suffix(t).unwrap_or(&url).trim_end_matches('/').to_owned();
    }
    if url.is_empty() {
        if cfg.protocol == LlmProtocol::Openai {
            return bad("Hãy nhập Base URL, ví dụ https://openrouter.ai/api/v1 hoặc http://localhost:11434/v1.");
        }
    } else {
        let ok = reqwest::Url::parse(&url).is_ok_and(|u| {
            matches!(u.scheme(), "http" | "https") && u.has_host() && u.username().is_empty() && u.password().is_none() && u.query().is_none() && u.fragment().is_none()
        });
        if !ok {
            return bad("Base URL phải là địa chỉ http:// hoặc https:// và không kèm tham số.");
        }
    }
    cfg.base_url = url;
    cfg.api_key = match cfg.api_key.map(|k| k.trim().to_owned()) {
        Some(k) => Some(k),
        // Khóa cũ chỉ dùng lại cho đúng địa chỉ cũ, để không ai lấy được khóa bằng cách trỏ sang máy chủ của họ.
        None => match current {
            Some(l) if l.cfg.protocol == cfg.protocol && l.cfg.base_url == cfg.base_url => l.cfg.api_key.clone(),
            Some(l) if l.cfg.api_key.as_ref().is_some_and(|k| !k.is_empty()) => return bad("Bạn đã đổi địa chỉ dịch vụ. Hãy nhập lại API key."),
            _ => None,
        },
    };
    Ok(cfg)
}

/// Tài khoản AI là của người quản lý nền tảng, không phải của tổ chức này: không cho xem đuôi khóa hay chép sang cấu hình riêng.
fn is_borrowed(app: &App, l: &Llm) -> bool {
    !l.saved && !app.tenant.is_root()
}

fn current(app: &App) -> LlmStatus {
    let llm = app.ai.llm();
    let s = status(llm.as_deref());
    if llm.is_some_and(|l| is_borrowed(app, &l)) { LlmStatus { key_hint: None, ..s } } else { s }
}

async fn admin(app: &App, a: &Actor) -> Result<()> {
    app.db.call(a, ops::need_site_admin).await
}

pub async fn get(State(app): State<App>, Auth(a): Auth) -> Result<Json<LlmStatus>> {
    admin(&app, &a).await?;
    Ok(Json(current(&app)))
}

pub async fn put(State(app): State<App>, Auth(a): Auth, Json(cfg): Json<LlmConfig>) -> Result<Json<LlmStatus>> {
    admin(&app, &a).await?;
    let cfg = checked(cfg, app.ai.llm().filter(|l| !is_borrowed(&app, l)).as_deref())?;
    if cfg.protocol == LlmProtocol::Anthropic && cfg.api_key.as_deref().unwrap_or_default().is_empty() {
        return bad("Hãy nhập API key.");
    }
    let llm = Llm::build(cfg.clone(), true, app.tenant.guarded)?;
    app.db
        .call(&a, move |c| {
            c.run("INSERT INTO settings VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![SETTING, serde_json::to_string(&cfg)?])
        })
        .await?;
    app.ai.set(Some(llm));
    Ok(Json(current(&app)))
}

/// Bỏ cấu hình trên web, quay về biến môi trường.
pub async fn reset(State(app): State<App>, Auth(a): Auth) -> Result<Json<LlmStatus>> {
    admin(&app, &a).await?;
    let tenant = app.tenant.clone();
    let llm = app
        .db
        .call(&a, move |c| {
            c.run("DELETE FROM settings WHERE key=?", [SETTING])?;
            Ok(Llm::load(c, &tenant))
        })
        .await?;
    app.ai.set(llm);
    Ok(Json(current(&app)))
}

/// Thử gọi mô hình thật với cấu hình chưa lưu, và kiểm tra nó có biết gọi công cụ không.
pub async fn test(State(app): State<App>, Auth(a): Auth, Json(cfg): Json<LlmConfig>) -> Result<Json<LlmTest>> {
    admin(&app, &a).await?;
    let (cur, no_key) = (app.ai.llm(), cfg.api_key.is_none());
    let llm = match (&cur, checked(cfg, cur.as_deref())?) {
        // Giữ nguyên client đang chạy: nó có thể đăng nhập bằng hồ sơ thay vì khóa.
        (Some(l), c) if l.cfg == c => (**l).clone(),
        // Khóa của nền tảng chỉ dùng với đúng cấu hình của nền tảng.
        (Some(l), _) if is_borrowed(&app, l) && no_key => return bad("Hãy nhập API key của tổ chức bạn."),
        (_, c) => Llm::build(c, true, app.tenant.guarded)?,
    };
    let (tx, mut rx) = mpsc::channel(64);
    let drain = tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let history = [json!({ "role": "user", "content": "Gọi công cụ list_boards để xem các bảng của tôi." })];
    let mut shown = String::new();
    let call = llm.turn("Bạn là trợ lý. Khi được yêu cầu thì gọi công cụ, không hỏi lại.", &history, true, &tx, &mut shown);
    let r = tokio::time::timeout(Duration::from_secs(90), call).await;
    drop(tx);
    let _ = drain.await;
    Ok(Json(match r {
        Err(_) => LlmTest { ok: false, message: "Quá 90 giây mà mô hình chưa trả lời.".into() },
        Ok(Err(m)) => LlmTest { ok: false, message: m },
        Ok(Ok(t)) if t.calls.is_empty() => LlmTest {
            ok: false,
            message: format!("Kết nối được tới {}, nhưng mô hình không gọi công cụ. Nó trả lời được câu hỏi chung nhưng không đọc hay sửa được bảng. Nên chọn mô hình có hỗ trợ gọi công cụ (tool calling).", llm.model()),
        },
        Ok(Ok(_)) => LlmTest { ok: true, message: format!("Kết nối tốt. {} trả lời và gọi được công cụ.", llm.model()) },
    }))
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn hides_leading_think_block_across_chunks() {
        let mut f = ThinkFilter::default();
        let out: String = ["<th", "ink>nghĩ", " ngợi</thi", "nk>\n\nXin", " chào <think>"].iter().map(|s| f.push(s)).collect();
        assert_eq!(out, "Xin chào <think>");
        let mut f = ThinkFilter::default();
        assert_eq!(f.push("Chào"), "Chào");
    }

    #[test]
    fn key_is_not_reused_for_another_address() {
        let cfg = |url: &str, key: Option<&str>| LlmConfig { protocol: LlmProtocol::Openai, base_url: url.into(), model: "m".into(), api_key: key.map(Into::into) };
        let cur = Llm::build(checked(cfg("https://a.vn/v1/chat/completions", Some("bi-mat-123456")), None).unwrap(), true, false).unwrap();
        assert_eq!(cur.cfg.base_url, "https://a.vn/v1");
        assert_eq!(checked(cfg("https://a.vn/v1/", None), Some(&cur)).unwrap().api_key.as_deref(), Some("bi-mat-123456"));
        assert!(checked(cfg("https://b.vn/v1", None), Some(&cur)).is_err());
        assert!(checked(cfg("file:///etc/passwd", Some("x")), None).is_err());
        assert_eq!(status(Some(&cur)).key_hint.as_deref(), Some("3456"));
        assert!(status(Some(&cur)).config.api_key.is_none());
    }

    #[test]
    fn rebuild_keeps_only_text() {
        let items = [
            ChatItem::User { text: "a".into() },
            ChatItem::Assistant { text: "b".into() },
            ChatItem::Tool { id: "1".into(), label: "x".into(), ok: Some(true) },
            ChatItem::Assistant { text: "c".into() },
            ChatItem::Assistant { text: "⚠ lỗi".into() },
        ];
        assert_eq!(Llm::rebuild(&items), vec![json!({"role":"user","content":"a"}), json!({"role":"assistant","content":"b\n\nc"})]);
    }
}
