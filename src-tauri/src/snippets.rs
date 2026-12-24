use serde::{Deserialize, Serialize};
#[derive(Deserialize, Serialize)]
pub struct Snippet {
    pub id: String,
    pub name: String,
    pub command: String,
}
pub fn validate(items: &[Snippet]) -> Result<(), String> {
    if items.len() > 100 {
        return Err("最多保存 100 条常用命令".into());
    }
    let mut ids = std::collections::HashSet::new();
    for s in items {
        if s.id.is_empty()
            || s.id.len() > 80
            || !ids.insert(&s.id)
            || s.name.trim().is_empty()
            || s.name.chars().count() > 80
            || s.command.trim().is_empty()
            || s.command.chars().count() > 4096
            || s.command
                .chars()
                .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
        {
            return Err("命令名称或内容无效：仅支持非空单行命令，不允许控制字符或重复 ID".into());
        }
    }
    Ok(())
}
#[tauri::command(async)]
pub fn snippets_save(
    state: tauri::State<'_, std::sync::Mutex<crate::store::Store>>,
    items: Vec<Snippet>,
) -> Result<(), String> {
    validate(&items)?;
    state.lock().map_err(|e| e.to_string())?.setting_set(
        "terminal.snippets",
        &serde_json::to_string(&items).map_err(|e| e.to_string())?,
    )
}
