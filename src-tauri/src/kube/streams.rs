use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tokio_util::{
    sync::CancellationToken,
    task::{task_tracker::TaskTrackerToken, TaskTracker},
};

#[derive(Clone, Default)]
pub(crate) struct Streams {
    entries: Arc<Mutex<HashMap<String, CancellationToken>>>,
    tasks: TaskTracker,
}

pub(crate) struct Stream {
    entries: Arc<Mutex<HashMap<String, CancellationToken>>>,
    id: String,
    pub(crate) cancel: CancellationToken,
    _task: TaskTrackerToken,
}

impl Drop for Stream {
    fn drop(&mut self) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.remove(&self.id);
        }
    }
}

impl Streams {
    pub(crate) fn register(
        &self,
        id: String,
        limit: usize,
        full_message: &str,
    ) -> Result<Stream, String> {
        let mut entries = self.entries.lock().map_err(|e| e.to_string())?;
        if self.tasks.is_closed() {
            return Err("Conch 正在退出。".into());
        }
        if entries.len() >= limit || entries.contains_key(&id) {
            return Err(full_message.into());
        }
        let cancel = CancellationToken::new();
        entries.insert(id.clone(), cancel.clone());
        Ok(Stream {
            entries: self.entries.clone(),
            id,
            cancel,
            _task: self.tasks.token(),
        })
    }

    pub(crate) fn stop(&self, id: &str) -> Result<(), String> {
        if let Some(token) = self.entries.lock().map_err(|e| e.to_string())?.get(id) {
            token.cancel();
        }
        Ok(())
    }

    pub(crate) fn stop_window(&self, prefix: &str) {
        self.stop_matching(|id| id.starts_with(prefix));
    }

    pub(crate) fn stop_matching(&self, matches: impl Fn(&str) -> bool) {
        let entries = self.entries.lock().unwrap_or_else(|error| error.into_inner());
        for (_, token) in entries.iter().filter(|(id, _)| matches(id)) {
            token.cancel();
        }
    }

    pub(crate) async fn shutdown(&self) {
        {
            let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            self.tasks.close();
            for token in entries.values() {
                token.cancel();
            }
        }
        self.tasks.wait().await;
    }

}
