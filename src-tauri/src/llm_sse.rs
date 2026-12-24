//! Protocol-specific SSE frame parsers for OpenAI/Azure, Anthropic Messages, and Google Gemini.

use crate::llm::{AccumulatedCall, SseState, StreamEvent, MAX_FRAME, MAX_RESPONSE};
use crate::llm_protocols::normalize_protocol;
use serde_json::Value;

pub fn parse_openai_frame(
    frame: &str,
    state: &mut SseState,
) -> Result<(Vec<StreamEvent>, bool), String> {
    let mut events = Vec::new();
    let mut had_tool_delta = false;
    for line in frame.lines() {
        if state.done {
            break;
        }
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data.is_empty() {
            continue;
        }
        if data == "[DONE]" {
            events.extend(state.finish()?);
            state.done = true;
            events.push(StreamEvent::Done);
            continue;
        }
        let v: Value = serde_json::from_str(data).map_err(|e| format!("SSE JSON: {e}"))?;
        if let Some(error) = v.get("error").filter(|error| !error.is_null()) {
            return Err(format!(
                "Provider 流错误：{}",
                error["message"]
                    .as_str()
                    .unwrap_or("未知错误")
                    .chars()
                    .take(500)
                    .collect::<String>()
            ));
        }
        let delta = &v["choices"][0]["delta"];
        if !state.finished {
            if let Some(text) = delta["reasoning_content"].as_str().filter(|s| !s.is_empty()) {
                state
                    .replay
                    .reasoning_content
                    .get_or_insert_with(String::new)
                    .push_str(text);
                events.push(StreamEvent::ReasoningDelta { text: text.into() });
            }
            if let Some(text) = delta["content"].as_str().filter(|s| !s.is_empty()) {
                state.replay.content.push_str(text);
                events.push(StreamEvent::Delta { text: text.into() });
            }
            if let Some(calls) = delta["tool_calls"].as_array() {
                for call in calls {
                    let index = call["index"].as_u64().unwrap_or(0);
                    if index >= 16 || (calls.len() > 1 && call["index"].as_u64().is_none()) {
                        return Err("模型命令数量超限或索引缺失，未执行命令".into());
                    }
                    had_tool_delta = true;
                    let accumulated = state.calls.entry(index).or_default();
                    if let Some(id) = call["id"].as_str() {
                        accumulated.id = Some(id.into());
                    }
                    if let Some(name) = call["function"]["name"].as_str() {
                        accumulated.name = Some(name.into());
                    }
                    let args = call["function"]["arguments"].as_str().unwrap_or("");
                    if accumulated.arguments.len().saturating_add(args.len()) > MAX_FRAME {
                        return Err("模型工具参数超过 1 MiB 上限".into());
                    }
                    accumulated.arguments.push_str(args);
                }
            }
            if state.replay.content.len()
                + state.replay.reasoning_content.as_ref().map_or(0, String::len)
                > MAX_RESPONSE
            {
                return Err("模型响应超过 8 MiB 上限".into());
            }
            if let Some(reason) = v["choices"][0]["finish_reason"].as_str() {
                if reason.is_empty() {
                    // OpenAI-compatible gateways (OneAPI/DashScope/Ollama) emit "" on intermediate chunks.
                } else if matches!(reason, "stop" | "tool_calls" | "end_turn")
                    || (reason == "length" && state.calls.is_empty() && !state.replay.content.is_empty())
                {
                    events.extend(state.finish()?);
                } else {
                    return Err(format!("模型未完整返回（{reason}），未执行本轮命令"));
                }
            }
        }
        if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
            let cached = u["prompt_tokens_details"]["cached_tokens"]
                .as_u64()
                .or_else(|| u["prompt_cache_hit_tokens"].as_u64())
                .unwrap_or(0);
            events.push(StreamEvent::Usage {
                input: u["prompt_tokens"].as_u64().unwrap_or(0),
                output: u["completion_tokens"].as_u64().unwrap_or(0),
                cached_tokens: cached,
            });
        }
    }
    Ok((events, had_tool_delta))
}

pub fn parse_anthropic_frame(
    frame: &str,
    state: &mut SseState,
) -> Result<(Vec<StreamEvent>, bool), String> {
    let mut events = Vec::new();
    let mut had_tool_delta = false;
    let mut event_name: Option<String> = None;
    let mut data_lines: Vec<&str> = Vec::new();

    for line in frame.lines() {
        let trimmed = line.trim_end_matches('\r');
        if let Some(ev) = trimmed.strip_prefix("event:") {
            event_name = Some(ev.trim().to_string());
        } else if let Some(d) = trimmed.strip_prefix("data:") {
            data_lines.push(d.trim());
        }
    }
    if data_lines.is_empty() || state.done {
        return Ok((events, false));
    }
    let raw = data_lines.join("\n");
    let v: Value = serde_json::from_str(&raw).map_err(|e| format!("Anthropic SSE JSON: {e}"))?;
    let ev_type = event_name
        .as_deref()
        .or_else(|| v["type"].as_str())
        .unwrap_or("");

    match ev_type {
        "error" => {
            let msg = v["error"]["message"]
                .as_str()
                .unwrap_or("Anthropic 未知流错误")
                .chars()
                .take(500)
                .collect::<String>();
            return Err(format!("Provider 流错误：{msg}"));
        }
        "message_start" => {
            let u = &v["message"]["usage"];
            if !u.is_null() {
                let raw_in = u["input_tokens"].as_u64().unwrap_or(0);
                let cache_create = u["cache_creation_input_tokens"].as_u64().unwrap_or(0);
                let cache_read = u["cache_read_input_tokens"].as_u64().unwrap_or(0);
                state.usage_input = raw_in.saturating_add(cache_create).saturating_add(cache_read);
                state.usage_cached = cache_read;
                state.usage_output = u["output_tokens"].as_u64().unwrap_or(0);
            }
        }
        "content_block_start" if !state.finished => {
            let idx = v["index"].as_u64().unwrap_or(0);
            let block = &v["content_block"];
            if block["type"].as_str() == Some("tool_use") {
                if !state.calls.contains_key(&idx) && state.calls.len() >= 16 {
                    return Err("模型命令数量超限，未执行命令".into());
                }
                had_tool_delta = true;
                let entry = state.calls.entry(idx).or_default();
                if let Some(id) = block["id"].as_str() {
                    entry.id = Some(id.into());
                }
                if let Some(name) = block["name"].as_str() {
                    entry.name = Some(name.into());
                }
                if let Some(obj) = block["input"].as_object() {
                    entry.arguments = serde_json::to_string(obj).unwrap_or_else(|_| "{}".into());
                }
            }
        }
        "content_block_delta" if !state.finished => {
            let idx = v["index"].as_u64().unwrap_or(0);
            let delta = &v["delta"];
            match delta["type"].as_str() {
                Some("text_delta") => {
                    if let Some(text) = delta["text"].as_str().filter(|s| !s.is_empty()) {
                        state.replay.content.push_str(text);
                        events.push(StreamEvent::Delta { text: text.into() });
                    }
                }
                Some("thinking_delta") => {
                    if let Some(thinking) = delta["thinking"].as_str().filter(|s| !s.is_empty()) {
                        state
                            .replay
                            .reasoning_content
                            .get_or_insert_with(String::new)
                            .push_str(thinking);
                        events.push(StreamEvent::ReasoningDelta {
                            text: thinking.into(),
                        });
                    }
                }
                Some("input_json_delta") => {
                    if !state.calls.contains_key(&idx) && state.calls.len() >= 16 {
                        return Err("模型命令数量超限，未执行命令".into());
                    }
                    had_tool_delta = true;
                    let partial = delta["partial_json"].as_str().unwrap_or("");
                    let entry = state.calls.entry(idx).or_default();
                    // If `content_block_start` seeded "{}" for a zero-arg placeholder and real JSON chunks stream in, replace the placeholder.
                    if entry.arguments == "{}" && !partial.is_empty() {
                        entry.arguments.clear();
                    }
                    if entry.arguments.len().saturating_add(partial.len()) > MAX_FRAME {
                        return Err("模型工具参数超过 1 MiB 上限".into());
                    }
                    entry.arguments.push_str(partial);
                }
                _ => {}
            }
            if state.replay.content.len()
                + state.replay.reasoning_content.as_ref().map_or(0, String::len)
                > MAX_RESPONSE
            {
                return Err("模型响应超过 8 MiB 上限".into());
            }
        }
        "message_delta" => {
            if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
                if let Some(out) = u["output_tokens"].as_u64() {
                    state.usage_output = out;
                }
                if let Some(r_in) = u["input_tokens"].as_u64() {
                    let cc = u["cache_creation_input_tokens"].as_u64().unwrap_or(0);
                    let cr = u["cache_read_input_tokens"]
                        .as_u64()
                        .unwrap_or(state.usage_cached);
                    state.usage_input = r_in.saturating_add(cc).saturating_add(cr);
                    state.usage_cached = cr;
                }
                events.push(StreamEvent::Usage {
                    input: state.usage_input,
                    output: state.usage_output,
                    cached_tokens: state.usage_cached,
                });
            }
            if let Some(reason) = v["delta"]["stop_reason"].as_str() {
                if !matches!(reason, "end_turn" | "tool_use" | "stop_sequence") {
                    return Err(format!("模型未完整返回（{reason}），未执行本轮命令"));
                }
                events.extend(state.finish()?);
            }
        }
        "message_stop" => {
            events.extend(state.finish()?);
            state.done = true;
            events.push(StreamEvent::Done);
        }
        _ => {}
    }
    Ok((events, had_tool_delta))
}

pub fn parse_gemini_frame(
    frame: &str,
    state: &mut SseState,
) -> Result<(Vec<StreamEvent>, bool), String> {
    let mut events = Vec::new();
    let mut had_tool_delta = false;
    for line in frame.lines() {
        if state.done {
            break;
        }
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data.is_empty() {
            continue;
        }
        let v: Value = serde_json::from_str(data).map_err(|e| format!("Gemini SSE JSON: {e}"))?;
        if let Some(error) = v.get("error").filter(|e| !e.is_null()) {
            let msg = error["message"]
                .as_str()
                .unwrap_or("Gemini 流错误")
                .chars()
                .take(500)
                .collect::<String>();
            return Err(format!("Provider 流错误：{msg}"));
        }
        if let Some(u) = v.get("usageMetadata").filter(|u| !u.is_null()) {
            state.usage_input = state
                .usage_input
                .max(u["promptTokenCount"].as_u64().unwrap_or(0));
            state.usage_output = state
                .usage_output
                .max(u["candidatesTokenCount"].as_u64().unwrap_or(0));
            state.usage_cached = state
                .usage_cached
                .max(u["cachedContentTokenCount"].as_u64().unwrap_or(0));
        }
        if !state.finished {
            if let Some(cand) = v["candidates"].as_array().and_then(|a| a.first()) {
                if let Some(parts) = cand["content"]["parts"].as_array() {
                    for part in parts {
                        let is_thought = part["thought"].as_bool().unwrap_or(false);
                        if let Some(text) = part["text"].as_str().filter(|s| !s.is_empty()) {
                            if is_thought {
                                state
                                    .replay
                                    .reasoning_content
                                    .get_or_insert_with(String::new)
                                    .push_str(text);
                                events.push(StreamEvent::ReasoningDelta { text: text.into() });
                            } else {
                                state.replay.content.push_str(text);
                                events.push(StreamEvent::Delta { text: text.into() });
                            }
                        }
                        if let Some(fc) = part.get("functionCall").filter(|f| f.is_object()) {
                            let idx = state.calls.len() as u64;
                            if idx >= 16 {
                                return Err("模型命令数量超限，未执行命令".into());
                            }
                            had_tool_delta = true;
                            let name = fc["name"].as_str().map(str::to_owned);
                            let args =
                                serde_json::to_string(&fc["args"]).unwrap_or_else(|_| "{}".into());
                            if args.len() > MAX_FRAME {
                                return Err("模型工具参数超过 1 MiB 上限".into());
                            }
                            let id = fc["id"]
                                .as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| format!("gemini_call_{idx}"));
                            state.calls.insert(
                                idx,
                                AccumulatedCall {
                                    id: Some(id),
                                    name,
                                    arguments: args,
                                },
                            );
                        }
                    }
                }
                if state.replay.content.len()
                    + state.replay.reasoning_content.as_ref().map_or(0, String::len)
                    > MAX_RESPONSE
                {
                    return Err("模型响应超过 8 MiB 上限".into());
                }
                if let Some(reason) = cand["finishReason"].as_str() {
                    if !matches!(reason, "STOP" | "") {
                        return Err(format!("模型未完整返回（{reason}），未执行本轮命令"));
                    }
                    if reason == "STOP" {
                        events.extend(state.finish()?);
                        if state.usage_input > 0 || state.usage_output > 0 || state.usage_cached > 0 {
                            events.push(StreamEvent::Usage {
                                input: state.usage_input,
                                output: state.usage_output,
                                cached_tokens: state.usage_cached,
                            });
                            state.usage_input = 0;
                            state.usage_output = 0;
                            state.usage_cached = 0;
                        }
                    }
                }
            }
        }
    }
    Ok((events, had_tool_delta))
}

pub fn parse_protocol_frame(
    protocol: &str,
    frame: &str,
    state: &mut SseState,
) -> Result<(Vec<StreamEvent>, bool), String> {
    match normalize_protocol(protocol).unwrap_or("openai") {
        "anthropic" => parse_anthropic_frame(frame, state),
        "gemini" => parse_gemini_frame(frame, state),
        _ => parse_openai_frame(frame, state),
    }
}
