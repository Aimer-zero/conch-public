use crate::store::Store;
use rusqlite::params;
use serde_json::{json, Value};
use std::sync::Mutex;
use tauri::State;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryCursor {
    created_at: String,
    id: String,
}

fn search(s: &Store, query: &str, kind: &str, before: Option<HistoryCursor>) -> Result<Value, String> {
    if query.encode_utf16().count() > 512 || !["", "inspection", "operation"].contains(&kind)
        || before.as_ref().is_some_and(|c| c.id.is_empty() || c.id.len() > 100 || c.created_at.len() > 40)
    {
        return Err("无效的历史搜索条件".into());
    }
    let cursor_sql = if before.is_some() { "AND (created_at,id)<(?2,?3)" } else { "" };
    let sql = format!("SELECT id,kind,title,created_at FROM batch_records
         WHERE (?1='' OR kind=?1)
         {cursor_sql}
         AND (?4='' OR instr(lower(title),lower(?4))>0 OR instr(created_at,?4)>0
              OR EXISTS (SELECT 1 FROM json_each(CASE WHEN json_valid(data) THEN data ELSE '{{}}' END,'$.rows')
                         WHERE instr(lower(json_extract(CASE WHEN type='object' THEN value ELSE '{{}}' END,'$.host')),lower(?4))>0)
              OR EXISTS (SELECT 1 FROM json_each(CASE WHEN json_valid(data) THEN data ELSE '{{}}' END,'$.targets')
                         WHERE instr(lower(json_extract(CASE WHEN type='object' THEN value ELSE '{{}}' END,'$.label')),lower(?4))>0))
         ORDER BY created_at DESC,id DESC LIMIT 51");
    let mut stmt = s.conn.prepare(&sql).map_err(|e|e.to_string())?;
    let rows = stmt.query_map(params![kind, before.as_ref().map(|c| &c.created_at), before.as_ref().map(|c| &c.id), query],
        |r| Ok(json!({"id":r.get::<_,String>(0)?,"kind":r.get::<_,String>(1)?,"title":r.get::<_,String>(2)?,"createdAt":r.get::<_,String>(3)?})))
        .map_err(|e|e.to_string())?;
    let mut records = rows.collect::<Result<Vec<_>,_>>().map_err(|e|e.to_string())?;
    let more = records.len() > 50;
    records.truncate(50);
    let next = if more { records.last().map(|r|json!({"createdAt":r["createdAt"],"id":r["id"]})) } else { None };
    Ok(json!({"records":records,"next":next}))
}

#[tauri::command(async)]
pub fn batch_history_search(state: State<'_, Mutex<Store>>, query: String, kind: String, before: Option<HistoryCursor>) -> Result<Value, String> {
    search(&*state.lock().map_err(|e| e.to_string())?, &query, &kind, before)
}

pub fn save(
    s: &Store,
    id: &str,
    kind: &str,
    title: &str,
    created: &str,
    data: &Value,
) -> Result<(), String> {
    s.conn.execute("INSERT INTO batch_records(id,kind,title,created_at,data) VALUES(?1,?2,?3,?4,?5)
        ON CONFLICT(id) DO UPDATE SET data=excluded.data,title=excluded.title WHERE kind=excluded.kind",
        params![id,kind,title,created,data.to_string()]).map_err(|e| e.to_string()).and_then(|n| if n == 1 { Ok(()) } else { Err("记录类型冲突".into()) })
}
pub fn get(s: &Store, id: &str) -> Result<Value, String> {
    let text: String = s
        .conn
        .query_row("SELECT data FROM batch_records WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}
fn validate_inspection(record: &Value) -> Result<(), String> {
    let rows = record["rows"].as_array().ok_or("记录缺少结果数组")?;
    if rows.len() > 100 || !record["summary"].is_string() {
        return Err("无效的巡检结果".into());
    }
    let mut keys = std::collections::HashSet::new();
    for r in rows {
        let key = r["key"].as_str().ok_or("结果缺少 ID")?;
        if !keys.insert(key)
            || !r["host"].is_string()
            || !r["sid"].is_string()
            || !r["check"]["id"].is_string()
            || !r["check"]["title"].is_string()
            || !r["check"]["command"].is_string()
            || !["排队中", "执行中", "完成", "失败", "已停止", "中断未知"]
                .contains(&r["state"].as_str().unwrap_or(""))
        {
            return Err("无效的巡检结果字段".into());
        }
        if !r["result"].is_null()
            && serde_json::from_value::<crate::pty::ExecResult>(r["result"].clone()).is_err()
        {
            return Err("无效的命令结果".into());
        }
    }
    Ok(())
}
#[tauri::command]
pub fn batch_history_save(state: State<'_, Mutex<Store>>, record: Value) -> Result<(), String> {
    let id = record["id"].as_str().ok_or("缺少记录 ID")?;
    let created = record["createdAt"].as_str().ok_or("缺少记录时间")?;
    let title = record["title"].as_str().ok_or("缺少记录标题")?;
    if record["kind"] != "inspection"
        || id.len() > 100
        || id.is_empty()
        || created.len() > 40
        || title.len() > 4000
        || record.to_string().len() > 3_000_000
    {
        return Err("无效或过大的巡检记录".into());
    }
    validate_inspection(&record)?;
    let s = state.lock().map_err(|e| e.to_string())?;
    save(&s, id, "inspection", title, created, &record)
}
#[tauri::command]
pub fn batch_history_list(state: State<'_, Mutex<Store>>) -> Result<Vec<Value>, String> {
    let s = state.lock().map_err(|e| e.to_string())?;
    let mut q = s.conn.prepare("SELECT id,kind,title,created_at FROM batch_records ORDER BY created_at DESC,rowid DESC LIMIT 200").map_err(|e| e.to_string())?;
    let rows = q.query_map([], |r| Ok(json!({"id":r.get::<_,String>(0)?,"kind":r.get::<_,String>(1)?,"title":r.get::<_,String>(2)?,"createdAt":r.get::<_,String>(3)?}))).map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}
#[tauri::command]
pub fn batch_history_get(state: State<'_, Mutex<Store>>, id: String) -> Result<Value, String> {
    get(&*state.lock().map_err(|e| e.to_string())?, &id)
}

pub fn delete(s: &Store, id: &str) -> Result<bool, String> {
    if id.is_empty() || id.len() > 100 {
        return Err("无效的记录 ID".into());
    }
    let changed = s
        .conn
        .execute("DELETE FROM batch_records WHERE id=?1", [id])
        .map_err(|e| e.to_string())?;
    Ok(changed > 0)
}

pub fn clear(s: &Store, kind: &str) -> Result<usize, String> {
    if !["", "inspection", "operation"].contains(&kind) {
        return Err("无效的记录类型".into());
    }
    let changed = if kind.is_empty() {
        s.conn.execute("DELETE FROM batch_records", [])
    } else {
        s.conn.execute("DELETE FROM batch_records WHERE kind=?1", [kind])
    }
    .map_err(|e| e.to_string())?;
    Ok(changed)
}

#[tauri::command]
pub fn batch_history_delete(state: State<'_, Mutex<Store>>, id: String) -> Result<bool, String> {
    delete(&*state.lock().map_err(|e| e.to_string())?, &id)
}

#[tauri::command]
pub fn batch_history_clear(state: State<'_, Mutex<Store>>, kind: String) -> Result<usize, String> {
    clear(&*state.lock().map_err(|e| e.to_string())?, &kind)
}
fn markdown(data: &Value) -> String {
    fn block(value: &str) -> String {
        value
            .lines()
            .map(|l| format!("    {l}"))
            .collect::<Vec<_>>()
            .join("\n")
    }
    let mut out = String::from(
        "# Conch 批量任务报告\n\n原始输出与 AI 结论仅供人工核验，不代表已修复。\n\n## 任务\n\n",
    );
    out.push_str(&block(&format!(
        "{}\n{}\n{}",
        data["title"].as_str().unwrap_or(""),
        data["createdAt"].as_str().unwrap_or(""),
        data["id"].as_str().unwrap_or("")
    )));
    if let Some(rows) = data["rows"].as_array() {
        for (i, r) in rows.iter().enumerate() {
            out.push_str(&format!(
                "\n\n## 证据 E{}\n\n{}\n\n{}\n",
                i + 1,
                block(&format!(
                    "{} · {} · {}\n命令：{}\n退出码：{} / 截断：{}",
                    r["host"].as_str().unwrap_or(""),
                    r["check"]["title"].as_str().unwrap_or(""),
                    r["state"].as_str().unwrap_or(""),
                    r["check"]["command"].as_str().unwrap_or(""),
                    r["result"]["code"],
                    r["result"]["truncated"]
                )),
                block(
                    r["error"]
                        .as_str()
                        .or(r["result"]["output"].as_str())
                        .unwrap_or("无输出")
                )
            ));
        }
        out.push_str(&format!(
            "\n## AI 分析（需核验）\n\n{}\n\n## 反馈\n\n{}\n",
            block(data["summary"].as_str().unwrap_or("未生成")),
            block(&format!(
                "{}\n{}",
                data["feedback"].as_str().unwrap_or("未评价"),
                data["feedbackReason"].as_str().unwrap_or("")
            ))
        ));
    } else {
        out.push_str(&format!(
            "\n\n## 运维命令与逐台结果\n\n{}\n",
            block(&serde_json::to_string_pretty(data).unwrap_or_default())
        ));
    }
    out
}
#[tauri::command]
pub async fn batch_history_export(
    state: State<'_, Mutex<Store>>,
    id: String,
    format: String,
) -> Result<Option<String>, String> {
    if format != "json" && format != "md" {
        return Err("不支持的导出格式".into());
    }
    let data = { get(&*state.lock().map_err(|e| e.to_string())?, &id)? };
    let pretty = serde_json::to_string_pretty(&data).map_err(|e| e.to_string())?;
    let content = crate::redact::redact_sensitive(&if format == "md" {
        markdown(&data)
    } else {
        pretty
    });
    let path = rfd::AsyncFileDialog::new()
        .set_file_name(format!("conch-report.{format}"))
        .add_filter("Report", &[&format])
        .save_file()
        .await;
    match path {
        Some(p) => {
            tokio::fs::write(p.path(), content)
                .await
                .map_err(|e| e.to_string())?;
            Ok(Some(p.path().display().to_string()))
        }
        None => Ok(None),
    }
}
