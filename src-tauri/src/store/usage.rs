//! Persistent FinOps LLM Token & Cost Analytics (`llm_usage` table).

use super::Store;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::State;

fn default_source() -> String {
    "agent".into()
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmUsageInput {
    #[serde(default)]
    pub provider_id: Option<i64>,
    pub provider_name: String,
    pub model: String,
    #[serde(default = "default_source")]
    pub source: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub cached_tokens: u64,
    #[serde(default)]
    pub estimated_usd: Option<f64>,
    #[serde(default)]
    pub ts: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmUsageRow {
    pub id: i64,
    pub ts: i64,
    pub provider_id: Option<i64>,
    pub provider_name: String,
    pub model: String,
    pub source: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub estimated_usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmUsageDaily {
    pub date: String,
    pub calls: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmUsageModelBreakdown {
    pub model: String,
    pub provider_name: String,
    pub calls: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmUsageSourceBreakdown {
    pub source: String,
    pub calls: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmUsageSummary {
    pub total_calls: u64,
    pub total_input_tokens: u64,
    pub total_output_tokens: u64,
    pub total_cached_tokens: u64,
    pub total_usd: f64,
    pub daily: Vec<LlmUsageDaily>,
    pub by_model: Vec<LlmUsageModelBreakdown>,
    pub by_source: Vec<LlmUsageSourceBreakdown>,
}

/// 2026 default model pricing (USD per 1M tokens: input, output, cached_input).
/// `input` represents total prompt tokens (including `cached` hit tokens).
pub fn estimate_usd(model: &str, input: u64, output: u64, cached: u64) -> f64 {
    let raw = model.trim().to_ascii_lowercase();
    let m = raw.rsplit('/').next().unwrap_or(raw.as_str());

    // Local / Ollama deployments are always $0.
    if m.contains("ollama")
        || m.ends_with(":latest")
        || m.contains(":7b")
        || m.contains(":8b")
        || m.contains(":14b")
        || m.contains(":32b")
        || m.contains(":70b")
        || m.starts_with("llama")
        || m.starts_with("mistral")
        || m.starts_with("codellama")
        || m.starts_with("phi-")
        || m.starts_with("gemma")
    {
        return 0.0;
    }

    let rates: Option<(f64, f64, f64)> = if m.contains("claude") {
        if m.contains("opus") {
            Some((15.0, 75.0, 1.50))
        } else if m.contains("haiku-3.5") || m.contains("3-5-haiku") || m.contains("haiku-4") || m.contains("4-haiku") {
            Some((0.80, 4.0, 0.08))
        } else if m.contains("haiku") {
            Some((0.25, 1.25, 0.03))
        } else {
            // Claude 4 / 3.7 / 3.5 Sonnet
            Some((3.0, 15.0, 0.30))
        }
    } else if m.starts_with("gpt-5") || m.contains("gpt-5") {
        if m.contains("nano") {
            Some((0.05, 0.40, 0.005))
        } else if m.contains("mini") {
            Some((0.25, 2.00, 0.025))
        } else {
            Some((1.25, 10.00, 0.125))
        }
    } else if m.contains("gpt-4.1") {
        if m.contains("nano") {
            Some((0.10, 0.40, 0.025))
        } else if m.contains("mini") {
            Some((0.40, 1.60, 0.10))
        } else {
            Some((2.00, 8.00, 0.50))
        }
    } else if m.contains("gpt-4o") {
        if m.contains("mini") {
            Some((0.15, 0.60, 0.075))
        } else {
            Some((2.50, 10.00, 1.25))
        }
    } else if m.starts_with("o3") || m.starts_with("o4-mini") {
        if m.contains("pro") {
            Some((20.0, 80.0, 5.0))
        } else if m.contains("mini") {
            Some((1.10, 4.40, 0.275))
        } else {
            Some((2.00, 8.00, 0.50))
        }
    } else if m.starts_with("o1") {
        if m.contains("mini") {
            Some((1.10, 4.40, 0.55))
        } else {
            Some((15.0, 60.0, 7.50))
        }
    } else if m.contains("gemini") {
        if m.contains("2.5-pro") {
            Some((1.25, 10.00, 0.3125))
        } else if m.contains("2.5-flash-lite") {
            Some((0.10, 0.40, 0.025))
        } else if m.contains("2.5-flash") {
            Some((0.30, 2.50, 0.075))
        } else if m.contains("2.0-flash-lite") {
            Some((0.075, 0.30, 0.01875))
        } else if m.contains("2.0") {
            Some((0.10, 0.40, 0.025))
        } else {
            Some((0.30, 2.50, 0.075))
        }
    } else if m.contains("deepseek") {
        if m.contains("reasoner") || m.contains("r1") {
            Some((0.55, 2.19, 0.14))
        } else {
            // DeepSeek-V3 / deepseek-chat
            Some((0.27, 1.10, 0.07))
        }
    } else if m.contains("qwen") {
        if m.contains("max") {
            Some((1.60, 6.40, 0.40))
        } else if m.contains("turbo") || m.contains("flash") {
            Some((0.05, 0.20, 0.0125))
        } else {
            // Qwen3 / Qwen-Plus / Qwen3-Coder
            Some((0.40, 1.20, 0.10))
        }
    } else {
        None
    };

    let Some((in_rate, out_rate, cached_rate)) = rates else {
        return 0.0;
    };
    let clamped_cached = cached.min(input);
    let uncached_input = input.saturating_sub(clamped_cached);
    let cost = (uncached_input as f64 * in_rate
        + clamped_cached as f64 * cached_rate
        + output as f64 * out_rate)
        / 1_000_000.0;
    (cost * 1_000_000.0).round() / 1_000_000.0
}

fn csv_escape_cell(raw: &str, neutralize_formula: bool) -> String {
    let trimmed_start = raw.trim_start();
    let needs_prefix = neutralize_formula
        && trimmed_start.starts_with(['=', '+', '-', '@', '\t', '\r']);
    let val = if needs_prefix {
        format!("'{raw}")
    } else {
        raw.to_string()
    };
    if val.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", val.replace('"', "\"\""))
    } else {
        val
    }
}

pub fn format_usage_csv(rows: &[LlmUsageRow]) -> String {
    let mut out = String::from(
        "timestamp,date_utc,provider_name,model,source,input_tokens,output_tokens,cached_tokens,estimated_usd\n",
    );
    for r in rows {
        let date = chrono::DateTime::from_timestamp(r.ts, 0)
            .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_default();
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{},{:.6}\n",
            r.ts,
            date,
            csv_escape_cell(&r.provider_name, true),
            csv_escape_cell(&r.model, true),
            csv_escape_cell(&r.source, true),
            r.input_tokens,
            r.output_tokens,
            r.cached_tokens,
            r.estimated_usd,
        ));
    }
    out
}

impl Store {
    pub fn ensure_usage_schema(&self) -> Result<(), String> {
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS llm_usage(
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    ts INTEGER NOT NULL,
                    provider_id INTEGER,
                    provider_name TEXT NOT NULL,
                    model TEXT NOT NULL,
                    source TEXT NOT NULL,
                    input_tokens INTEGER NOT NULL,
                    output_tokens INTEGER NOT NULL,
                    cached_tokens INTEGER NOT NULL DEFAULT 0,
                    estimated_usd REAL NOT NULL DEFAULT 0.0
                );
                CREATE INDEX IF NOT EXISTS llm_usage_ts ON llm_usage(ts DESC);",
            )
            .map_err(|e| e.to_string())
    }

    pub fn add_session_tokens(&self, session_id: i64, delta_tokens: u64) -> Result<(), String> {
        if session_id <= 0 || delta_tokens == 0 {
            return Ok(());
        }
        self.conn
            .execute(
                "UPDATE agent_sessions SET tokens_total = tokens_total + ?1 WHERE id = ?2",
                params![delta_tokens as i64, session_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn llm_usage_insert(&self, input: &LlmUsageInput) -> Result<(), String> {
        let ts = input.ts.unwrap_or_else(now_unix_secs);
        let provider_name: String = input.provider_name.trim().chars().take(128).collect();
        let model: String = input.model.trim().chars().take(256).collect();
        let source: String = input.source.trim().chars().take(64).collect();
        let source = if source.is_empty() { "agent".to_string() } else { source };
        let usd = input
            .estimated_usd
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or_else(|| {
                estimate_usd(&model, input.input_tokens, input.output_tokens, input.cached_tokens)
            });
        self.conn
            .execute(
                "INSERT INTO llm_usage(ts,provider_id,provider_name,model,source,input_tokens,output_tokens,cached_tokens,estimated_usd)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![
                    ts,
                    input.provider_id,
                    provider_name,
                    model,
                    source,
                    input.input_tokens as i64,
                    input.output_tokens as i64,
                    input.cached_tokens as i64,
                    usd,
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn llm_usage_rows(&self, days: Option<i64>) -> Result<Vec<LlmUsageRow>, String> {
        let cutoff = match days {
            Some(d) => now_unix_secs().saturating_sub(d.clamp(1, 3650) * 86_400),
            None => now_unix_secs().saturating_sub(30 * 86_400),
        };
        let mut st = self
            .conn
            .prepare(
                "SELECT id,ts,provider_id,provider_name,model,source,input_tokens,output_tokens,cached_tokens,estimated_usd
                 FROM llm_usage WHERE ts >= ?1 ORDER BY ts DESC, id DESC LIMIT 50000",
            )
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([cutoff], |r| {
                Ok(LlmUsageRow {
                    id: r.get(0)?,
                    ts: r.get(1)?,
                    provider_id: r.get(2)?,
                    provider_name: r.get(3)?,
                    model: r.get(4)?,
                    source: r.get(5)?,
                    input_tokens: r.get::<_, i64>(6)?.max(0) as u64,
                    output_tokens: r.get::<_, i64>(7)?.max(0) as u64,
                    cached_tokens: r.get::<_, i64>(8)?.max(0) as u64,
                    estimated_usd: r.get(9)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
    }

    pub fn llm_usage_summarize(&self, days: Option<i64>) -> Result<LlmUsageSummary, String> {
        let rows = self.llm_usage_rows(days)?;
        let mut total_calls = 0u64;
        let mut total_input = 0u64;
        let mut total_output = 0u64;
        let mut total_cached = 0u64;
        let mut total_usd = 0.0f64;

        let mut daily_map: BTreeMap<String, LlmUsageDaily> = BTreeMap::new();
        let mut model_map: BTreeMap<(String, String), LlmUsageModelBreakdown> = BTreeMap::new();
        let mut source_map: BTreeMap<String, LlmUsageSourceBreakdown> = BTreeMap::new();

        for r in rows {
            total_calls += 1;
            total_input = total_input.saturating_add(r.input_tokens);
            total_output = total_output.saturating_add(r.output_tokens);
            total_cached = total_cached.saturating_add(r.cached_tokens);
            total_usd += r.estimated_usd;

            let date = chrono::DateTime::from_timestamp(r.ts, 0)
                .map(|dt| dt.format("%Y-%m-%d").to_string())
                .unwrap_or_else(|| "1970-01-01".into());
            let d = daily_map.entry(date.clone()).or_insert_with(|| LlmUsageDaily {
                date,
                calls: 0,
                input_tokens: 0,
                output_tokens: 0,
                cached_tokens: 0,
                usd: 0.0,
            });
            d.calls += 1;
            d.input_tokens = d.input_tokens.saturating_add(r.input_tokens);
            d.output_tokens = d.output_tokens.saturating_add(r.output_tokens);
            d.cached_tokens = d.cached_tokens.saturating_add(r.cached_tokens);
            d.usd += r.estimated_usd;

            let m = model_map
                .entry((r.provider_name.clone(), r.model.clone()))
                .or_insert_with(|| LlmUsageModelBreakdown {
                    model: r.model.clone(),
                    provider_name: r.provider_name.clone(),
                    calls: 0,
                    input_tokens: 0,
                    output_tokens: 0,
                    cached_tokens: 0,
                    usd: 0.0,
                });
            m.calls += 1;
            m.input_tokens = m.input_tokens.saturating_add(r.input_tokens);
            m.output_tokens = m.output_tokens.saturating_add(r.output_tokens);
            m.cached_tokens = m.cached_tokens.saturating_add(r.cached_tokens);
            m.usd += r.estimated_usd;

            let s = source_map
                .entry(r.source.clone())
                .or_insert_with(|| LlmUsageSourceBreakdown {
                    source: r.source.clone(),
                    calls: 0,
                    input_tokens: 0,
                    output_tokens: 0,
                    cached_tokens: 0,
                    usd: 0.0,
                });
            s.calls += 1;
            s.input_tokens = s.input_tokens.saturating_add(r.input_tokens);
            s.output_tokens = s.output_tokens.saturating_add(r.output_tokens);
            s.cached_tokens = s.cached_tokens.saturating_add(r.cached_tokens);
            s.usd += r.estimated_usd;
        }

        let mut by_model: Vec<_> = model_map.into_values().collect();
        by_model.sort_by(|a, b| b.usd.total_cmp(&a.usd).then_with(|| b.calls.cmp(&a.calls)));
        let mut by_source: Vec<_> = source_map.into_values().collect();
        by_source.sort_by(|a, b| b.usd.total_cmp(&a.usd).then_with(|| b.calls.cmp(&a.calls)));

        Ok(LlmUsageSummary {
            total_calls,
            total_input_tokens: total_input,
            total_output_tokens: total_output,
            total_cached_tokens: total_cached,
            total_usd: (total_usd * 1_000_000.0).round() / 1_000_000.0,
            daily: daily_map.into_values().collect(),
            by_model,
            by_source,
        })
    }

    pub fn llm_usage_clear_all(&self) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM llm_usage", [])
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[tauri::command]
pub fn llm_usage_record(
    state: State<'_, Mutex<Store>>,
    input: LlmUsageInput,
) -> Result<(), String> {
    let store = state.lock().map_err(|e| e.to_string())?;
    store.llm_usage_insert(&input)
}

#[tauri::command]
pub fn llm_usage_summary(
    state: State<'_, Mutex<Store>>,
    days: Option<i64>,
) -> Result<LlmUsageSummary, String> {
    let store = state.lock().map_err(|e| e.to_string())?;
    store.llm_usage_summarize(days)
}

#[tauri::command]
pub async fn llm_usage_export_csv(
    state: State<'_, Mutex<Store>>,
    days: Option<i64>,
) -> Result<Option<String>, String> {
    let csv = {
        let store = state.lock().map_err(|e| e.to_string())?;
        let rows = store.llm_usage_rows(days)?;
        format_usage_csv(&rows)
    };
    let Some(file) = rfd::AsyncFileDialog::new()
        .set_file_name("conch-llm-usage.csv")
        .add_filter("CSV", &["csv"])
        .save_file()
        .await
    else {
        return Ok(None);
    };
    tokio::fs::write(file.path(), csv)
        .await
        .map_err(|e| format!("写入 CSV 文件失败：{e}"))?;
    Ok(Some(file.path().display().to_string()))
}

#[tauri::command]
pub fn llm_usage_clear(state: State<'_, Mutex<Store>>) -> Result<(), String> {
    let store = state.lock().map_err(|e| e.to_string())?;
    store.llm_usage_clear_all()
}
