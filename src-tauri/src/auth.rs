//! Ephemeral keyboard-interactive challenges. Answers never enter SQLite or logs.
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
};
use tauri::{Emitter, Manager, State};
use tokio::sync::oneshot;
pub type Responder = std::sync::Arc<
    dyn Fn(String, Vec<Prompt>) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<String>, String>> + Send>>
        + Send
        + Sync,
>;
#[derive(Clone, Debug)]
pub struct Context {
    pub app: tauri::AppHandle,
    pub sid: String,
    pub label: String,
}
impl Context {
    pub fn responder(self) -> Responder {
        std::sync::Arc::new(move |instructions, prompts| {
            let context = self.clone();
            Box::pin(async move { request(&context, instructions, prompts).await })
        })
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Prompt {
    pub text: String,
    pub echo: bool,
}
#[derive(Clone, Serialize)]
pub struct Challenge {
    pub id: u64,
    pub sid: String,
    pub label: String,
    pub instructions: String,
    pub prompts: Vec<Prompt>,
}
struct Pending {
    challenge: Challenge,
    response: oneshot::Sender<Vec<String>>,
}
#[derive(Default)]
pub struct Challenges(Mutex<HashMap<u64, Pending>>);
static NEXT: AtomicU64 = AtomicU64::new(1);
struct PendingGuard {
    app: tauri::AppHandle,
    id: u64,
}
impl Drop for PendingGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.app.state::<Challenges>().0.lock() {
            map.remove(&self.id);
        }
        let _ = self.app.emit("ssh-auth-closed", self.id);
    }
}
pub async fn request(
    context: &Context,
    instructions: String,
    prompts: Vec<Prompt>,
) -> Result<Vec<String>, String> {
    if prompts.len() > 16
        || prompts.iter().any(|p| p.text.len() > 2048)
        || instructions.len() > 8192
    {
        return Err("服务器认证提示过长".into());
    }
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let challenge = Challenge {
        id,
        sid: context.sid.clone(),
        label: context.label.clone(),
        instructions,
        prompts,
    };
    let (tx, rx) = oneshot::channel();
    context
        .app
        .state::<Challenges>()
        .0
        .lock()
        .map_err(|e| e.to_string())?
        .insert(
            id,
            Pending {
                challenge: challenge.clone(),
                response: tx,
            },
        );
    let _guard = PendingGuard {
        app: context.app.clone(),
        id,
    };
    context
        .app
        .emit("ssh-auth", challenge)
        .map_err(|e| e.to_string())?;
    rx.await.map_err(|_| "认证已取消".into())
}
impl Challenges {
    pub fn cancel(&self, sid: &str) {
        if let Ok(mut map) = self.0.lock() {
            map.retain(|_, p| p.challenge.sid != sid);
        }
    }
    fn respond(&self, sid: &str, id: u64, responses: Option<Vec<String>>) -> Result<(), String> {
        let mut map = self.0.lock().map_err(|e| e.to_string())?;
        let pending = map.get(&id).ok_or("认证请求已过期，请重新连接")?;
        if pending.challenge.sid != sid {
            return Err("认证会话不匹配".into());
        }
        if let Some(ref values) = responses {
            if values.len() != pending.challenge.prompts.len()
                || values.iter().any(|v| v.len() > 4096)
            {
                return Err("认证回答数量或长度无效".into());
            }
        }
        let pending = map.remove(&id).unwrap();
        if let Some(values) = responses {
            pending
                .response
                .send(values)
                .map_err(|_| "认证请求已过期".to_string())?;
        }
        Ok(())
    }
}
#[tauri::command]
pub fn ssh_auth_respond(
    state: State<'_, Challenges>,
    sid: String,
    id: u64,
    responses: Option<Vec<String>>,
) -> Result<(), String> {
    state.respond(&sid, id, responses)
}
