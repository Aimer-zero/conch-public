//! Multi-protocol LLM SSE streaming proxy (OpenAI / Anthropic / Gemini / Azure).
//!
//! Protocol request builders and SSE parsers live in `crate::llm_protocols`.

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio_util::sync::CancellationToken;

pub(crate) const MAX_FRAME: usize = 1024 * 1024;
pub(crate) const MAX_RESPONSE: usize = 8 * 1024 * 1024;

pub use crate::llm_protocols::to_openai_message;

/// Streaming events emitted over `llm://<sid>`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamEvent {
    Delta {
        text: String,
    },
    ReasoningDelta {
        text: String,
    },
    Reply {
        replay: AssistantReplay,
    },
    ToolCall {
        title: String,
        command: String,
        explanation: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        checkpoint: Option<serde_json::Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tool: Option<crate::agent_tools::ToolSpec>,
        #[serde(skip_serializing_if = "Option::is_none")]
        invalid: Option<String>,
    },
    ToolBatch {
        calls: Vec<BatchToolCall>,
    },
    MemoryProposal {
        id: String,
        kind: String,
        scope: Option<String>,
        title: String,
        content: String,
        evidence: Option<String>,
    },
    Usage {
        input: u64,
        output: u64,
        cached_tokens: u64,
    },
    Done,
    Error {
        message: String,
    },
}

/// One read-only structured call in a parallel batch.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BatchToolCall {
    pub id: String,
    pub title: String,
    pub command: String,
    pub explanation: String,
    pub tool: crate::agent_tools::ToolSpec,
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ProposedCommand {
    pub title: String,
    pub command: String,
    pub explanation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ToolOutcome {
    pub title: String,
    pub command: String,
    pub outcome: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct AssistantReplay {
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_arguments: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deferred_tool_calls: Vec<DeferredToolCall>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub parallel_batch: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct DeferredToolCall {
    pub id: String,
    pub arguments: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmImage {
    #[serde(default, alias = "media_type", alias = "mimeType", alias = "mime_type")]
    pub media_type: String,
    #[serde(alias = "dataBase64", alias = "data_base64")]
    pub data: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LlmMsg {
    pub role: String, // "system" | "user" | "assistant" | "tool"
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call: Option<ProposedCommand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_response: Option<ToolOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay: Option<AssistantReplay>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<LlmImage>,
}

#[derive(Debug, Clone)]
pub struct LlmConfig {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub protocol: String,
    pub api_version: String,
    pub proxy_url: String,
    pub prompt_caching: bool,
    pub provider_name: String,
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            base_url: String::new(),
            api_key: String::new(),
            model: String::new(),
            protocol: "openai".into(),
            api_version: String::new(),
            proxy_url: String::new(),
            prompt_caching: true,
            provider_name: String::new(),
        }
    }
}

pub const PROPOSE_TOOL_JSON: &str = r#"{
  "type": "function",
  "function": {
    "name": "propose_command",
    "description": "提议一条在当前目标主机、已展示工作目录中独立执行的 shell 命令。可先用只读命令获取项目与环境信息；每次根据真实结果决定下一步。审批与自动执行由 Conch 的本地规则决定。",
    "parameters": {
      "type": "object",
      "properties": {
        "title":   {"type": "string", "description": "一句话意图（简体中文）"},
        "command": {"type": "string", "description": "完整可执行的 shell 命令"},
        "explanation": {"type": "string", "description": "这条命令做什么、为何安全（简体中文）"},
        "checkpoint": {"type":"object","description":"运维任务的检查或变更计划；变更前必须提供独立验证及回滚方案。","properties":{
          "stage":{"type":"string","enum":["inspect","change"]},
          "plan":{"type":"object","properties":{
            "impact":{"type":"string"},
            "verify":{"type":"object","properties":{"command":{"type":"string"},"expect":{"type":"string"}},"required":["command","expect"]},
            "rollback":{"type":"object","properties":{"command":{"type":"string"},"verify":{"type":"object","properties":{"command":{"type":"string"},"expect":{"type":"string"}},"required":["command","expect"]}},"required":["command","verify"]},
            "rollbackUnavailable":{"type":"string"}
          },"required":["impact","verify"]}
        },"required":["stage"]}
      },
      "required": ["title", "command", "explanation"]
    }
  }
}"#;

pub fn propose_tool() -> serde_json::Value {
    serde_json::from_str(PROPOSE_TOOL_JSON).expect("PROPOSE_TOOL_JSON 为编译期常量，必然合法")
}

pub const TOOL_CALL_ID: &str = "propose_command";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtraLlmTool {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
    #[serde(default)]
    pub read_only: bool,
}

/// Shared streaming state across OpenAI, Anthropic, Gemini, and Azure parsers.
#[derive(Default)]
pub struct SseState {
    pub(crate) replay: AssistantReplay,
    pub(crate) calls: BTreeMap<u64, AccumulatedCall>,
    pub(crate) allowed_extra_tools: HashSet<String>,
    pub(crate) allowed_readonly_extra_tools: HashSet<String>,
    pub(crate) finished: bool,
    pub(crate) done: bool,
    pub(crate) usage_input: u64,
    pub(crate) usage_output: u64,
    pub(crate) usage_cached: u64,
}

#[derive(Default)]
pub(crate) struct AccumulatedCall {
    pub(crate) id: Option<String>,
    pub(crate) name: Option<String>,
    pub(crate) arguments: String,
}

impl SseState {
    pub(crate) fn finish(&mut self) -> Result<Vec<StreamEvent>, String> {
        if self.finished {
            return Ok(vec![]);
        }
        self.finished = true;
        let mut events = Vec::new();
        let mut ids = HashSet::new();
        for call in self.calls.values() {
            if call.name.as_deref().is_some_and(|n| {
                !crate::agent_tools::known(n) && !self.allowed_extra_tools.contains(n)
            }) {
                return Err("模型返回了不支持的工具".into());
            }
            if self.calls.len() > 1
                && !call.id.as_deref().is_some_and(|id| !id.is_empty() && ids.insert(id))
            {
                return Err("模型命令标识缺失或重复，未执行命令".into());
            }
            let well_formed = match call.name.as_deref().unwrap_or(crate::agent_tools::SHELL_TOOL) {
                crate::agent_tools::SHELL_TOOL => {
                    serde_json::from_str::<ProposedCommand>(&call.arguments).is_ok()
                }
                _ => {
                    serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&call.arguments)
                        .is_ok()
                }
            };
            if !well_formed {
                return Err("模型工具参数不完整或格式错误，未执行命令".into());
            }
        }
        if self.calls.len() >= 2 && self.calls.len() <= 8 {
            let mut batch = Vec::with_capacity(self.calls.len());
            let mut all_readonly = true;
            for call in self.calls.values() {
                let name = call.name.as_deref().unwrap_or(crate::agent_tools::SHELL_TOOL);
                if name == crate::agent_tools::SHELL_TOOL || name == crate::agent_tools::MEMORY_PROPOSE {
                    all_readonly = false;
                    break;
                }
                if self.allowed_readonly_extra_tools.contains(name) {
                    batch.push(BatchToolCall {
                        id: call.id.clone().expect("validated multi-call IDs"),
                        title: name.into(),
                        command: String::new(),
                        explanation: String::new(),
                        tool: crate::agent_tools::ToolSpec {
                            name: name.into(),
                            arguments: call.arguments.clone(),
                            read_only: true,
                        },
                    });
                    continue;
                }
                match crate::agent_tools::render(name, &call.arguments) {
                    Ok(r) if r.read_only => {
                        batch.push(BatchToolCall {
                            id: call.id.clone().expect("validated multi-call IDs"),
                            title: r.title,
                            command: r.command,
                            explanation: r.explanation,
                            tool: crate::agent_tools::ToolSpec {
                                name: name.into(),
                                arguments: call.arguments.clone(),
                                read_only: true,
                            },
                        });
                    }
                    _ => {
                        all_readonly = false;
                        break;
                    }
                }
            }
            if all_readonly && batch.len() == self.calls.len() {
                let first = self.calls.values().next().expect("len >= 2");
                self.replay.tool_call_id = first.id.clone();
                self.replay.tool_call_arguments = Some(first.arguments.clone());
                self.replay.tool_call_name =
                    first.name.clone().filter(|n| n != crate::agent_tools::SHELL_TOOL);
                self.replay.deferred_tool_calls = self
                    .calls
                    .values()
                    .skip(1)
                    .map(|call| DeferredToolCall {
                        id: call.id.clone().expect("validated multi-call IDs"),
                        arguments: call.arguments.clone(),
                        name: call.name.clone().filter(|n| n != crate::agent_tools::SHELL_TOOL),
                    })
                    .collect();
                self.replay.parallel_batch = true;
                events.push(StreamEvent::Reply {
                    replay: self.replay.clone(),
                });
                events.push(StreamEvent::ToolBatch { calls: batch });
                return Ok(events);
            }
        }
        let tool = match self.calls.values().next() {
            None => None,
            Some(call) => Some(match call.name.as_deref().unwrap_or(crate::agent_tools::SHELL_TOOL) {
                crate::agent_tools::SHELL_TOOL => {
                    let p = serde_json::from_str::<ProposedCommand>(&call.arguments)
                        .map_err(|_| "模型工具参数不完整或格式错误，未执行命令".to_string())?;
                    if p.command.trim().is_empty()
                        || p.command.len() > 48000
                        || p.title.len() > 2000
                        || p.explanation.len() > 16000
                    {
                        return Err("模型返回的命令为空或过长，请缩小操作范围".into());
                    }
                    StreamEvent::ToolCall {
                        title: p.title,
                        command: p.command,
                        explanation: p.explanation,
                        checkpoint: p.checkpoint,
                        tool: None,
                        invalid: None,
                    }
                }
                crate::agent_tools::MEMORY_PROPOSE => {
                    let id = call.id.clone().unwrap_or_else(|| TOOL_CALL_ID.into());
                    match crate::agent_tools::parse_memory_proposal(&call.arguments) {
                        Ok(m) => StreamEvent::MemoryProposal {
                            id,
                            kind: m.kind,
                            scope: m.scope,
                            title: m.title,
                            content: m.content,
                            evidence: m.evidence,
                        },
                        Err(reason) => StreamEvent::ToolCall {
                            title: "memory_propose 参数无效".into(),
                            command: String::new(),
                            explanation: String::new(),
                            checkpoint: None,
                            tool: Some(crate::agent_tools::ToolSpec {
                                name: crate::agent_tools::MEMORY_PROPOSE.into(),
                                arguments: call.arguments.clone(),
                                read_only: false,
                            }),
                            invalid: Some(reason),
                        },
                    }
                }
                name if self.allowed_extra_tools.contains(name) => StreamEvent::ToolCall {
                    title: name.into(),
                    command: String::new(),
                    explanation: String::new(),
                    checkpoint: None,
                    tool: Some(crate::agent_tools::ToolSpec {
                        name: name.into(),
                        arguments: call.arguments.clone(),
                        read_only: self.allowed_readonly_extra_tools.contains(name),
                    }),
                    invalid: None,
                },
                name => {
                    let spec = crate::agent_tools::ToolSpec {
                        name: name.into(),
                        arguments: call.arguments.clone(),
                        read_only: false,
                    };
                    match crate::agent_tools::render(name, &call.arguments) {
                        Ok(r) => StreamEvent::ToolCall {
                            title: r.title,
                            command: r.command,
                            explanation: r.explanation,
                            checkpoint: r.checkpoint,
                            tool: Some(crate::agent_tools::ToolSpec {
                                read_only: r.read_only,
                                ..spec
                            }),
                            invalid: None,
                        },
                        Err(reason) => StreamEvent::ToolCall {
                            title: format!("{name} 参数无效"),
                            command: String::new(),
                            explanation: String::new(),
                            checkpoint: None,
                            tool: Some(spec),
                            invalid: Some(reason),
                        },
                    }
                }
            }),
        };
        if let Some(first) = self.calls.values().next() {
            self.replay.tool_call_id = first.id.clone();
            self.replay.tool_call_arguments = Some(first.arguments.clone());
            self.replay.tool_call_name =
                first.name.clone().filter(|n| n != crate::agent_tools::SHELL_TOOL);
            self.replay.deferred_tool_calls = self
                .calls
                .values()
                .skip(1)
                .map(|call| DeferredToolCall {
                    id: call.id.clone().expect("validated multi-call IDs"),
                    arguments: call.arguments.clone(),
                    name: call.name.clone().filter(|n| n != crate::agent_tools::SHELL_TOOL),
                })
                .collect();
        }
        if self.replay.reasoning_content.is_some() || tool.is_some() {
            events.push(StreamEvent::Reply {
                replay: self.replay.clone(),
            });
        }
        events.extend(tool);
        Ok(events)
    }
}

pub fn parse_frame(frame: &str, state: &mut SseState) -> Result<(Vec<StreamEvent>, bool), String> {
    crate::llm_protocols::parse_openai_frame(frame, state)
}

pub async fn parse_sse(raw: &str) -> Result<Vec<StreamEvent>, String> {
    let mut events = Vec::new();
    let mut state = SseState::default();
    for frame in raw.split("\n\n") {
        let (evs, _) = parse_frame(frame, &mut state)?;
        events.extend(evs);
    }
    events.extend(state.finish()?);
    Ok(events)
}

pub fn load_config_from(
    get: &mut dyn FnMut(&str) -> Result<Option<String>, String>,
) -> Result<LlmConfig, String> {
    let raw = get("provider.default")?.ok_or("请先在设置中配置模型 Provider")?;
    let v: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| format!("provider.default 配置非法：{e}"))?;
    let name = v["name"]
        .as_str()
        .ok_or("provider.default 缺少 name 字段")?;
    let base_url = v["base_url"]
        .as_str()
        .ok_or("provider.default 缺少 base_url 字段")?
        .trim_end_matches('/')
        .to_string();
    let model = v["model"]
        .as_str()
        .ok_or("provider.default 缺少 model 字段")?;
    let protocol = v["protocol"].as_str().unwrap_or("openai");
    let protocol = crate::llm_protocols::normalize_protocol(protocol)?.to_string();
    let api_version = v["api_version"]
        .as_str()
        .or_else(|| v["apiVersion"].as_str())
        .unwrap_or("")
        .to_string();
    let proxy_url = v["proxy_url"]
        .as_str()
        .or_else(|| v["proxyUrl"].as_str())
        .unwrap_or("")
        .to_string();
    let prompt_caching = v["prompt_caching"]
        .as_bool()
        .or_else(|| v["promptCaching"].as_bool())
        .unwrap_or(true);
    let api_key = crate::secrets::get(&format!("llm.{name}.key"))?.ok_or(format!(
        "Provider「{name}」未保存 API Key，请先在设置中录入"
    ))?;
    Ok(LlmConfig {
        base_url,
        api_key,
        model: model.to_string(),
        protocol,
        api_version,
        proxy_url,
        prompt_caching,
        provider_name: name.to_string(),
    })
}

async fn blocking_config<F>(load: F, cancel: &CancellationToken) -> Result<Option<LlmConfig>, String>
where
    F: FnOnce() -> Result<LlmConfig, String> + Send + 'static,
{
    static LOOKUP: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let permit = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Ok(None),
        permit = LOOKUP.acquire() => permit.map_err(|e| e.to_string())?,
    };
    let job = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        load()
    });
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Ok(None),
        result = tokio::time::timeout(Duration::from_secs(120), job) => {
            result.map_err(|_| "读取模型凭据超时，请处理系统钥匙串授权后重试。")?
                .map_err(|e| e.to_string())?.map(Some)
        }
    }
}

fn classify_status(status: reqwest::StatusCode) -> String {
    match status.as_u16() {
        401 | 403 => "API Key 无效".into(),
        429 => "限流：请求过于频繁，请稍后重试".into(),
        408 | 504 => "网络超时".into(),
        _ => format!("Provider 返回错误：HTTP {status}"),
    }
}

fn map_reqwest_err(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "网络超时".into()
    } else if e.is_connect() {
        format!("网络连接失败：{e}")
    } else {
        format!("请求失败：{e}")
    }
}

pub async fn run_chat(
    cfg: &LlmConfig,
    messages: Vec<LlmMsg>,
    cancel: CancellationToken,
    on_event: impl FnMut(StreamEvent),
) -> Result<(), String> {
    run_chat_mode(cfg, messages, cancel, false, &[], false, on_event).await
}

async fn run_chat_mode(
    cfg: &LlmConfig,
    messages: Vec<LlmMsg>,
    cancel: CancellationToken,
    read_only: bool,
    extra_tools: &[ExtraLlmTool],
    only_extra_tools: bool,
    on_event: impl FnMut(StreamEvent),
) -> Result<(), String> {
    let mut output = on_event;
    let mut on_event = |mut event: StreamEvent| {
        if let StreamEvent::Error { message } = &mut event {
            if !cfg.api_key.is_empty() {
                *message = message.replace(&cfg.api_key, "[已隐藏]");
            }
        }
        output(event);
    };
    if cancel.is_cancelled() {
        on_event(StreamEvent::Done);
        return Ok(());
    }
    let prepared = crate::llm_protocols::prepare_request_with_options(
        cfg,
        &messages,
        read_only,
        extra_tools,
        only_extra_tools,
    )?;
    let explicit_proxy = crate::llm_protocols::validate_proxy_url(&cfg.proxy_url)?;
    let builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(180));
    let builder = crate::enterprise::apply_to_reqwest_builder(
        builder,
        &prepared.url,
        explicit_proxy.as_deref(),
    )
    .await?;
    let client = builder.build().map_err(|e| e.to_string())?;
    let mut req = client.post(&prepared.url).json(&prepared.body);
    for (k, v) in &prepared.headers {
        req = req.header(k.as_str(), v.as_str());
    }
    let response = tokio::select! {
        biased;
        _ = cancel.cancelled() => { on_event(StreamEvent::Done); return Ok(()); }
        response = req.send() => response,
    };
    let resp = match response {
        Ok(r) => r,
        Err(e) => {
            on_event(StreamEvent::Error {
                message: map_reqwest_err(&e),
            });
            return Ok(());
        }
    };
    let status = resp.status();
    if !status.is_success() {
        let detail = tokio::select! {
            biased;
            _ = cancel.cancelled() => { on_event(StreamEvent::Done); return Ok(()); }
            body = tokio::time::timeout(Duration::from_secs(3), async {
                let mut stream = resp.bytes_stream();
                let mut bytes = Vec::new();
                while let Some(Ok(chunk)) = stream.next().await {
                    bytes.extend_from_slice(&chunk[..chunk.len().min(1024 - bytes.len())]);
                    if bytes.len() == 1024 { break; }
                }
                String::from_utf8_lossy(&bytes).into_owned()
            }) => body.unwrap_or_default(),
        };
        let detail: String = detail.chars().take(200).collect();
        let message = if detail.is_empty() {
            classify_status(status)
        } else {
            format!("{}（{}）", classify_status(status), detail)
        };
        on_event(StreamEvent::Error { message });
        return Ok(());
    }
    let mut stream = resp.bytes_stream();
    let mut buf: Vec<u8> = Vec::new();
    let mut total = 0usize;
    let mut scan_from = 0usize;
    let mut sse_state = SseState {
        allowed_extra_tools: extra_tools.iter().map(|t| t.name.clone()).collect(),
        allowed_readonly_extra_tools: extra_tools
            .iter()
            .filter(|t| t.read_only)
            .map(|t| t.name.clone())
            .collect(),
        ..Default::default()
    };
    let mut done_sent = false;
    let pkey = crate::llm_protocols::provider_key(cfg);
    let mut handle_events = |events: Vec<StreamEvent>, done_sent: &mut bool| {
        for mut ev in events {
            if let StreamEvent::Reply { replay } = &mut ev {
                replay.provider = Some(pkey.clone());
            }
            if matches!(ev, StreamEvent::Done) {
                *done_sent = true;
            }
            on_event(ev);
        }
    };
    loop {
        let chunk = tokio::select! {
            _ = cancel.cancelled() => {
                if !done_sent {
                    on_event(StreamEvent::Done);
                }
                return Ok(());
            }
            c = stream.next() => c,
        };
        let Some(chunk) = chunk else { break };
        let bytes = match chunk {
            Ok(b) => b,
            Err(e) => {
                on_event(StreamEvent::Error {
                    message: map_reqwest_err(&e),
                });
                return Ok(());
            }
        };
        total = total.saturating_add(bytes.len());
        if total > MAX_RESPONSE {
            on_event(StreamEvent::Error {
                message: "模型响应超过 8 MiB 上限，已停止接收".into(),
            });
            return Ok(());
        }
        buf.extend_from_slice(&bytes);
        loop {
            let lf = buf[scan_from..]
                .windows(2)
                .position(|w| w == b"\n\n")
                .map(|i| (i + scan_from, 2));
            let crlf = buf[scan_from..]
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .map(|i| (i + scan_from, 4));
            let boundary = [lf, crlf].into_iter().flatten().min_by_key(|(i, _)| *i);
            if boundary.map_or(buf.len() > MAX_FRAME, |(i, _)| i > MAX_FRAME) {
                on_event(StreamEvent::Error {
                    message: "SSE 单帧超过 1 MiB 上限，已停止接收".into(),
                });
                return Ok(());
            }
            let Some((idx, delimiter)) = boundary else {
                scan_from = buf.len().saturating_sub(3);
                break;
            };
            scan_from = 0;
            let frame = match String::from_utf8(buf.drain(..idx + delimiter).collect::<Vec<u8>>()) {
                Ok(f) => f,
                Err(e) => {
                    on_event(StreamEvent::Error {
                        message: format!("SSE 帧非 UTF-8：{e}"),
                    });
                    return Ok(());
                }
            };
            match crate::llm_protocols::parse_protocol_frame(&cfg.protocol, &frame, &mut sse_state) {
                Ok((evs, _)) => {
                    handle_events(evs, &mut done_sent);
                    if done_sent {
                        return Ok(());
                    }
                }
                Err(message) => {
                    on_event(StreamEvent::Error { message });
                    return Ok(());
                }
            }
        }
    }
    let rest = String::from_utf8_lossy(&buf).trim().to_string();
    if !rest.is_empty() {
        match crate::llm_protocols::parse_protocol_frame(&cfg.protocol, &rest, &mut sse_state) {
            Ok((evs, _)) => handle_events(evs, &mut done_sent),
            Err(message) => {
                on_event(StreamEvent::Error { message });
                return Ok(());
            }
        }
    }
    match sse_state.finish() {
        Ok(evs) => handle_events(evs, &mut done_sent),
        Err(message) => {
            on_event(StreamEvent::Error { message });
            return Ok(());
        }
    }
    if !done_sent {
        on_event(StreamEvent::Done);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn chat(
    app: &AppHandle,
    sid: &str,
    messages: Vec<LlmMsg>,
    cancel: CancellationToken,
    request_id: Option<String>,
    provider: String,
    read_only: bool,
    session_id: Option<i64>,
    usage_source: Option<String>,
    extra_tools: Vec<ExtraLlmTool>,
    only_extra_tools: bool,
) -> Result<(), String> {
    let event_name = format!("llm://{sid}");
    let cfg = blocking_config(
        move || load_config_from(&mut |key| Ok((key == "provider.default").then(|| provider.clone()))),
        &cancel,
    )
    .await?;
    let Some(cfg) = cfg else {
        let _ = app.emit(
            &event_name,
            serde_json::json!({"type":"done","requestId":request_id}),
        );
        return Ok(());
    };
    let mut usage_in = 0u64;
    let mut usage_out = 0u64;
    let mut usage_cached = 0u64;
    let res = run_chat_mode(
        &cfg,
        messages,
        cancel,
        read_only,
        &extra_tools,
        only_extra_tools,
        |ev| {
        if let StreamEvent::Usage {
            input,
            output,
            cached_tokens,
        } = &ev
        {
            usage_in = usage_in.max(*input);
            usage_out = usage_out.max(*output);
            usage_cached = usage_cached.max(*cached_tokens);
        }
        let mut value = serde_json::to_value(ev).unwrap_or_default();
        value["requestId"] = serde_json::json!(request_id);
        let _ = app.emit(&event_name, value);
    })
    .await;

    if usage_in > 0 || usage_out > 0 || usage_cached > 0 {
        if let Some(store_state) = app.try_state::<Mutex<crate::store::Store>>() {
            if let Ok(store) = store_state.lock() {
                let source = usage_source
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("agent")
                    .to_string();
                let _ = store.llm_usage_insert(&crate::store::LlmUsageInput {
                    provider_id: None,
                    provider_name: if cfg.provider_name.is_empty() {
                        cfg.protocol.clone()
                    } else {
                        cfg.provider_name.clone()
                    },
                    model: cfg.model.clone(),
                    source,
                    input_tokens: usage_in,
                    output_tokens: usage_out,
                    cached_tokens: usage_cached,
                    estimated_usd: None,
                    ts: None,
                });
                if let Some(sess_id) = session_id {
                    let _ = store.add_session_tokens(sess_id, usage_in.saturating_add(usage_out));
                }
            }
        }
    }
    res
}

pub type AbortMap = std::collections::HashMap<String, std::sync::Arc<CancellationToken>>;

pub fn register_abort(map: &mut AbortMap, sid: &str) -> std::sync::Arc<CancellationToken> {
    let token = std::sync::Arc::new(CancellationToken::new());
    if let Some(old) = map.insert(sid.to_string(), std::sync::Arc::clone(&token)) {
        old.cancel();
    }
    token
}

pub fn reclaim_abort(map: &mut AbortMap, sid: &str, token: &std::sync::Arc<CancellationToken>) {
    if map
        .get(sid)
        .is_some_and(|cur| std::sync::Arc::ptr_eq(cur, token))
    {
        map.remove(sid);
    }
}

pub fn verify_recipient(current: &str, approved: Option<&str>) -> Result<(), String> {
    let approved = approved.ok_or("模型接收方尚未确认，请重新发送")?;
    let parse = |raw: &str| {
        serde_json::from_str::<serde_json::Value>(raw)
            .map_err(|_| "模型接收方配置无效".to_string())
    };
    let current = parse(current)?;
    let approved = parse(approved)?;
    if ["name", "base_url", "model"]
        .iter()
        .any(|key| current[*key].as_str().is_none() || current[*key] != approved[*key])
    {
        return Err("模型服务已切换，本次内容未发送；请确认是否携带旧历史".into());
    }
    Ok(())
}
