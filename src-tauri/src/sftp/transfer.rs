use super::registry::next_transfer_id;
use super::*;
use crate::pty::SessionManager;
use crate::store::Store;
use crate::transfer_queue::BandwidthLimiter;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::OpenFlags;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use tauri::State;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct TransferJob {
    pub(super) items: Vec<TransferItem>,
    pub(super) uploading: bool,
    pub(super) done: usize,
    pub(super) id: String,
    pub(super) partials: HashSet<usize>,
}

impl TransferJob {
    pub(super) fn queue_record(
        &self,
        scope: String,
        server: String,
        account: String,
    ) -> Result<crate::transfer_queue::Record, String> {
        let destination = self
            .items
            .first()
            .map(|item| {
                if self.uploading {
                    item.remote.clone()
                } else {
                    item.local.display().to_string()
                }
            })
            .unwrap_or_default();
        let mut record = crate::transfer_queue::Record::new(
            self.id.clone(),
            scope,
            server,
            account,
            "SFTP",
            if self.uploading { "upload" } else { "download" },
            destination,
        );
        record.total = self
            .items
            .iter()
            .try_fold(0u64, |n, item| n.checked_add(item.size))
            .ok_or("传输大小超出范围")?;
        record.items = self.items.len();
        record.done = self.done;
        // Partial bytes are counted only after their contents have been verified again.
        record.transferred = self.items[..self.done].iter().map(|item| item.size).sum();
        Ok(record)
    }
}

pub(super) fn save_job(store: &Store, scope: &str, job: &TransferJob) -> Result<(), String> {
    let json = serde_json::to_string(job).map_err(|e| e.to_string())?;
    store
        .conn
        .execute(
            "INSERT INTO sftp_jobs(id, scope, job_json) VALUES (?1, ?2, ?3) ON CONFLICT(id) DO UPDATE SET job_json=excluded.job_json WHERE scope=excluded.scope",
            rusqlite::params![job.id, scope, json],
        )
        .map_err(|e| format!("传输进度保存失败，已停止：{e}"))?;
    Ok(())
}

pub(super) fn load_job(store: &Store, scope: &str, id: &str) -> Result<TransferJob, String> {
    let json: String = store
        .conn
        .query_row(
            "SELECT job_json FROM sftp_jobs WHERE id=?1 AND scope=?2",
            rusqlite::params![id, scope],
            |r| r.get(0),
        )
        .map_err(|_| "找不到此主机的传输记录；不会在其他目标恢复".to_string())?;
    let job: TransferJob =
        serde_json::from_str(&json).map_err(|_| "传输记录损坏，未覆盖原记录".to_string())?;
    if job.id != id
        || job.items.len() > MAX_ITEMS
        || job.done > job.items.len()
        || job.partials.iter().any(|i| *i >= job.items.len())
    {
        return Err("传输记录无效".into());
    }
    Ok(job)
}

pub(super) fn delete_job(store: &Store, scope: &str, id: &str) -> Result<(), String> {
    store
        .conn
        .execute(
            "DELETE FROM sftp_jobs WHERE id=?1 AND scope=?2",
            rusqlite::params![id, scope],
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[derive(Serialize)]
pub struct SavedTransfer {
    id: String,
    direction: &'static str,
    done: usize,
    total: usize,
    destination: String,
    running: bool,
}

#[tauri::command]
pub fn sftp_jobs_list(
    mgr: State<'_, SessionManager>,
    transfers: State<'_, Transfers>,
    state: State<'_, Mutex<Store>>,
    sid: String,
) -> Result<Vec<SavedTransfer>, String> {
    let scope = mgr.sftp_binding(&sid)?.scope;
    let store = state.lock().map_err(|e| e.to_string())?;
    let mut stmt = store
        .conn
        .prepare("SELECT id FROM sftp_jobs WHERE scope=?1 ORDER BY rowid DESC LIMIT 100")
        .map_err(|e| e.to_string())?;
    let ids = stmt
        .query_map([&scope], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    ids.iter()
        .map(|id| {
            let job = load_job(&store, &scope, id)?;
            Ok(SavedTransfer {
                id: id.clone(),
                direction: if job.uploading { "upload" } else { "download" },
                done: job.done,
                total: job.items.len(),
                destination: job
                    .items
                    .first()
                    .map(|i| {
                        if job.uploading {
                            i.remote.clone()
                        } else {
                            i.local.display().to_string()
                        }
                    })
                    .unwrap_or_default(),
                running: transfers.is_job_running(id)?,
            })
        })
        .collect()
}

#[tauri::command]
pub fn sftp_job_discard(
    mgr: State<'_, SessionManager>,
    transfers: State<'_, Transfers>,
    state: State<'_, Mutex<Store>>,
    sid: String,
    id: String,
) -> Result<(), String> {
    let scope = mgr.sftp_binding(&sid)?.scope;
    if transfers.is_job_running(&id)? {
        return Err("请先停止此传输".into());
    }
    let mut store = state.lock().map_err(|e| e.to_string())?;
    let tx = store.conn.transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "DELETE FROM transfer_records WHERE id=?1 AND json_extract(record_json,'$.scope')=?2",
        rusqlite::params![id, scope],
    )
    .map_err(|e| e.to_string())?;
    tx.execute(
        "DELETE FROM sftp_jobs WHERE id=?1 AND scope=?2",
        rusqlite::params![id, scope],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

// Reconcile a crash after publishing a file but before committing its checkpoint.
// Only a full byte comparison can mark the item complete; never overwrite an existing target.
pub(super) async fn published_matches(
    session: &SftpSession,
    item: &TransferItem,
    uploading: bool,
) -> Result<bool, String> {
    if uploading {
        if !bounded(session.try_exists(&item.remote)).await? {
            return Ok(false);
        }
        let target_meta = bounded(session.symlink_metadata(&item.remote)).await?;
        let source_meta = tokio::fs::symlink_metadata(&item.local)
            .await
            .map_err(|e| e.to_string())?;
        if !target_meta.file_type().is_file()
            || target_meta.size != Some(item.size)
            || !source_meta.is_file()
            || source_meta.len() != item.size
        {
            return Err("目标已存在或源文件已变化，未覆盖".into());
        }
        let mut source = tokio::fs::File::open(&item.local)
            .await
            .map_err(|e| e.to_string())?;
        let mut target = bounded(session.open(&item.remote)).await?;
        verify_prefix(&mut source, &mut target, item.size).await?;
    } else {
        let meta = match tokio::fs::symlink_metadata(&item.local).await {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.to_string()),
        };
        let source_meta = bounded(session.symlink_metadata(&item.remote)).await?;
        if !meta.is_file()
            || meta.len() != item.size
            || !source_meta.file_type().is_file()
            || source_meta.size != Some(item.size)
        {
            return Err("目标已存在或源文件已变化，未覆盖".into());
        }
        let mut source = bounded(session.open(&item.remote)).await?;
        let mut target = tokio::fs::File::open(&item.local)
            .await
            .map_err(|e| e.to_string())?;
        verify_prefix(&mut source, &mut target, item.size).await?;
    }
    Ok(true)
}

pub(super) fn new_job(items: Vec<TransferItem>, uploading: bool) -> TransferJob {
    TransferJob {
        items,
        uploading,
        done: 0,
        partials: HashSet::new(),
        id: next_transfer_id(),
    }
}

#[tauri::command]
pub fn sftp_cancel(transfers: State<'_, Transfers>, sid: String) -> Result<(), String> {
    let _ = transfers.cancel_session(&sid)?;
    Ok(())
}

// Compare the complete existing prefix before seeking. A changed source or substituted partial
// must never be silently appended to. Bounded buffers also work for multi-gigabyte files.
pub(super) async fn verify_prefix<R: AsyncRead + Unpin, W: AsyncRead + Unpin>(
    source: &mut R,
    partial: &mut W,
    length: u64,
) -> Result<(), String> {
    let mut left = length;
    let mut a = vec![0; 64 * 1024];
    let mut b = vec![0; 64 * 1024];
    while left > 0 {
        let n = left.min(a.len() as u64) as usize;
        bounded(source.read_exact(&mut a[..n])).await?;
        bounded(partial.read_exact(&mut b[..n])).await?;
        if a[..n] != b[..n] {
            return Err("断点内容与源文件不一致；请保留残片并重新选择目标，不会覆盖".into());
        }
        left -= n as u64;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn resume_file(
    session: &SftpSession,
    item: &TransferItem,
    uploading: bool,
    temp: &str,
    created: &mut bool,
    progress: impl Fn(Progress),
    cancel: &CancellationToken,
    limiter: Option<Arc<BandwidthLimiter>>,
) -> Result<(), String> {
    if uploading {
        let meta = tokio::fs::symlink_metadata(&item.local)
            .await
            .map_err(|e| e.to_string())?;
        if !meta.is_file() || meta.len() != item.size {
            return Err("源文件类型或大小已改变".into());
        }
        let mut source = tokio::fs::File::open(&item.local)
            .await
            .map_err(|e| e.to_string())?;
        let mut target = if *created {
            let meta = bounded(session.symlink_metadata(temp)).await?;
            if !meta.file_type().is_file() || meta.size.is_none() {
                return Err("断点文件类型异常".into());
            }
            bounded(session.open_with_flags(temp, OpenFlags::READ | OpenFlags::WRITE)).await?
        } else {
            let target = bounded(session.open_with_flags(
                temp,
                OpenFlags::READ | OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
            ))
            .await?;
            *created = true;
            target
        };
        let offset = bounded(target.metadata())
            .await?
            .size
            .ok_or("无法读取断点大小")?;
        if offset > item.size {
            return Err("断点大小超过源文件，拒绝续传".into());
        }
        tokio::select! {
            r = verify_prefix(&mut source, &mut target, offset) => r?,
            _ = cancel.cancelled() => return Err("已取消传输，断点保留".into()),
        }
        bounded(target.seek(std::io::SeekFrom::Start(offset))).await?;
        let report_copy = |p: Progress| {
            progress(Progress {
                transferred: offset + p.transferred,
                total: item.size,
            })
        };
        let upload_mode = if offset == 0 && super::sftp_get_line_mode() {
            super::AsciiLineMode::UploadToLf
        } else {
            super::AsciiLineMode::Binary
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err("已取消传输，断点保留".into()),
            r = super::copy_with_mode(&mut source, &mut target, item.size - offset, &report_copy, limiter, cancel, upload_mode) => r?,
        }
        bounded(target.shutdown()).await?;
        if let Some(attrs) = &item.source {
            if file_snapshot(session, &item.local, &item.remote, true)
                .await?
                .as_ref()
                != Some(attrs)
            {
                return Err("源文件在传输期间变化，未发布".into());
            }
            preserve_metadata(session, &item.local, temp, false, attrs).await?;
        }
        prepare_replace(session, item, true, temp).await?;
        // v3 rename fails if the final name already exists.
        if let Err(e) = bounded(session.rename(temp, &item.remote)).await {
            return Err(restore_after_publish_failure(session, item, true, temp, e).await);
        }
    } else {
        let meta = bounded(session.symlink_metadata(&item.remote)).await?;
        if !meta.file_type().is_file() || meta.size != Some(item.size) {
            return Err("源文件类型或大小已改变".into());
        }
        let mut source = bounded(session.open(&item.remote)).await?;
        let local_temp = item.local.with_file_name(temp);
        if *created
            && !tokio::fs::symlink_metadata(&local_temp)
                .await
                .map_err(|e| e.to_string())?
                .is_file()
        {
            return Err("断点文件类型异常".into());
        }
        let mut target = tokio::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(!*created)
            .open(&local_temp)
            .await
            .map_err(|e| e.to_string())?;
        *created = true;
        let offset = target.metadata().await.map_err(|e| e.to_string())?.len();
        if offset > item.size {
            return Err("断点大小超过源文件，拒绝续传".into());
        }
        tokio::select! {
            r = verify_prefix(&mut source, &mut target, offset) => r?,
            _ = cancel.cancelled() => return Err("已取消传输，断点保留".into()),
        }
        let report_copy = |p: Progress| {
            progress(Progress {
                transferred: offset + p.transferred,
                total: item.size,
            })
        };
        let download_mode = if offset == 0 && super::sftp_get_line_mode() {
            super::AsciiLineMode::DownloadToLocal
        } else {
            super::AsciiLineMode::Binary
        };
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err("已取消传输，断点保留".into()),
            r = super::copy_with_mode(&mut source, &mut target, item.size - offset, &report_copy, limiter, cancel, download_mode) => r?,
        }
        bounded(target.sync_all()).await?;
        bounded(source.shutdown()).await?;
        drop(target);
        if let Some(attrs) = &item.source {
            if file_snapshot(session, &item.local, &item.remote, false)
                .await?
                .as_ref()
                != Some(attrs)
            {
                return Err("源文件在传输期间变化，未发布".into());
            }
            preserve_metadata(session, &local_temp, &item.remote, true, attrs).await?;
        }
        prepare_replace(session, item, false, temp).await?;
        // Atomic no-clobber publish with safe fallback when hard_link is unsupported (FAT32/exFAT/SMB/FUSE).
        if let Err(e) = publish_local(&local_temp, &item.local).await {
            return Err(
                restore_after_publish_failure(session, item, false, temp, format!("发布文件失败：{e}"))
                    .await,
            );
        }
    }
    Ok(())
}

pub(super) async fn run_job_checkpointed(
    session: &SftpSession,
    job: &mut TransferJob,
    report: &impl Fn(BatchProgress),
    cancel: &CancellationToken,
    checkpoint: &impl Fn(&TransferJob) -> Result<(), String>,
    limiter: Option<Arc<BandwidthLimiter>>,
) -> Result<(), String> {
    let total = job
        .items
        .iter()
        .try_fold(0u64, |n, i| n.checked_add(i.size))
        .ok_or("传输大小超出范围")?;
    let mut transferred: u64 = job.items[..job.done].iter().map(|i| i.size).sum();
    while job.done < job.items.len() {
        if cancel.is_cancelled() {
            return Err("已取消传输，断点保留；可重试继续".into());
        }
        let index = job.done;
        let item = job.items[index].clone();
        if item.skip {
            job.done += 1;
            checkpoint(job)?;
            transferred += item.size;
            continue;
        }
        let progress = |p: Progress| {
            report(BatchProgress {
                transferred: transferred + p.transferred,
                total,
                items_done: index,
                items_total: job.items.len(),
                current_path: item.remote.clone(),
                phase: "transferring",
            })
        };
        progress(Progress {
            transferred: 0,
            total: item.size,
        });
        if item.directory {
            if item.merge {
                if !file_snapshot(session, &item.local, &item.remote, !job.uploading)
                    .await?
                    .is_some_and(|m| m.directory)
                {
                    return Err("合并目标目录已变化".into());
                }
            } else if job.uploading {
                bounded(session.create_dir(&item.remote)).await?;
            } else {
                tokio::fs::create_dir(&item.local)
                    .await
                    .map_err(|e| e.to_string())?;
            }
        } else {
            let name = format!(".conch-{}-{index}.part", job.id);
            let temp = if job.uploading {
                let (parent, _) = item.remote.rsplit_once('/').ok_or("远端路径无父目录")?;
                child_path(if parent.is_empty() { "/" } else { parent }, &name)?
            } else {
                name
            };
            // Store creation state even when cancellation drops the transfer future.
            let mut created = job.partials.contains(&index);
            let backup_exists = if item.existing.is_some() {
                file_snapshot(
                    session,
                    &item.local.with_file_name(format!("{temp}.bak")),
                    &format!("{temp}.bak"),
                    !job.uploading,
                )
                .await?
                .is_some()
            } else {
                false
            };
            let published = if created && (item.existing.is_none() || backup_exists) {
                tokio::select! {
                    result = published_matches(session, &item, job.uploading) => result?,
                    _ = cancel.cancelled() => return Err("已取消校验，断点保留".into()),
                }
            } else {
                false
            };
            if published {
                job.done += 1;
                checkpoint(job)?;
                transferred += item.size;
                continue;
            }
            // Exclusive reservation before the cancellable file-copy path avoids losing ownership.
            if !created {
                if job.uploading {
                    let mut f = bounded(session.open_with_flags(
                        &temp,
                        OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
                    ))
                    .await?;
                    bounded(f.shutdown()).await?;
                } else {
                    tokio::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(item.local.with_file_name(&temp))
                        .await
                        .map_err(|e| e.to_string())?;
                }
                job.partials.insert(index);
                created = true;
                checkpoint(job)?;
            }
            resume_file(
                session,
                &item,
                job.uploading,
                &temp,
                &mut created,
                progress,
                cancel,
                limiter.clone(),
            )
            .await
            .map_err(|e| format!("{}：{e}；断点残片：{temp}", item.remote))?;
        }
        transferred += item.size;
        job.done += 1;
        checkpoint(job)?;
        report(BatchProgress {
            transferred,
            total,
            items_done: job.done,
            items_total: job.items.len(),
            current_path: item.remote.clone(),
            phase: "transferring",
        });
    }
    // Set directory times/modes after children; do not change merged directory metadata.
    for item in job.items.iter().rev().filter(|i| i.directory && !i.merge) {
        if let Some(attrs) = &item.source {
            preserve_metadata(session, &item.local, &item.remote, !job.uploading, attrs).await?;
        }
    }
    report(BatchProgress {
        transferred,
        total,
        items_done: job.done,
        items_total: job.items.len(),
        current_path: String::new(),
        phase: "complete",
    });
    Ok(())
}

/// Native dialogs choose local paths; the frontend cannot silently read/write arbitrary local paths.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn sftp_transfer(
    queue: State<'_, crate::transfer_queue::Queue>,
    mgr: State<'_, SessionManager>,
    transfers: State<'_, Transfers>,
    state: State<'_, Mutex<Store>>,
    sid: String,
    dir: String,
    name: Option<String>,
    direction: String,
    retry: Option<bool>,
    job_id: Option<String>,
    paths: Option<Vec<PathBuf>>,
    conflict: Option<ConflictPolicy>,
    progress: Channel<BatchProgress>,
) -> Result<Option<String>, String> {
    valid_path(&dir)?;
    if !["upload", "upload-folder", "download"].contains(&direction.as_str()) {
        return Err("不支持的传输方向".into());
    }
    let binding = mgr.sftp_binding(&sid)?;
    let scope = binding.scope.clone();
    let restored = if let Some(id) = &job_id {
        Some(load_job(
            &*state.lock().map_err(|e| e.to_string())?,
            &scope,
            id,
        )?)
    } else {
        None
    };
    let is_retry = job_id.is_some() || retry.unwrap_or(false);
    let (server, account, host_key) = crate::transfer_queue::ssh_identity(&scope)?;
    let server = mgr.ssh_target(&sid).map(|v| v.1).unwrap_or(server);

    if is_retry {
        let (task_id, job, persistent_id) = if let Some(restored) = restored {
            let tid = restored.id.clone();
            (
                tid.clone(),
                Arc::new(tokio::sync::Mutex::new(Some(restored))),
                Some(tid),
            )
        } else {
            let prev = transfers.latest_retry_job(&sid, &scope)?;
            let prev_id = prev
                .lock()
                .await
                .as_ref()
                .map(|j| j.id.clone())
                .ok_or("扫描未完成，请重新选择文件")?;
            (prev_id.clone(), prev, Some(prev_id))
        };
        let cancel = CancellationToken::new();
        transfers.register(
            &sid,
            &scope,
            task_id.clone(),
            Arc::clone(&job),
            cancel.clone(),
            persistent_id,
        )?;
        let result = async {
            let record = match job.lock().await.as_ref() {
                Some(saved) => saved.queue_record(scope.clone(), server, account)?,
                None => return Err("扫描未完成，请重新选择文件".into()),
            };
            let initial_progress = BatchProgress {
                transferred: record.transferred,
                total: record.total,
                items_done: record.done,
                items_total: record.items,
                current_path: record.destination.clone(),
                phase: "queued",
            };
            let record_id = record.id.clone();
            let queued = queue.begin(
                &*state.lock().map_err(|e| e.to_string())?,
                record,
                &sid,
                cancel.clone(),
            )?;
            let limiter = Some(queue.limiter_for(&record_id));
            let work = async {
                let _ = progress.send(initial_progress);
                // Acquire queue slot BEFORE opening an SFTP SSH channel so queued jobs
                // never pin SSH MaxSessions slots.
                let _slots = queue.acquire(&host_key, &cancel).await?;
                let resolved = resolve_session(&mgr, &sid, &binding).await?;
                let mut saved = job.lock().await;
                let inner = async {
                    let checkpoint = |j: &TransferJob| {
                        let store = state.lock().map_err(|e| e.to_string())?;
                        save_job(&store, &scope, j)?;
                        queued.save(&store)
                    };
                    let report = |p: BatchProgress| {
                        queued.progress(p.phase, p.transferred, p.total, p.items_done, p.items_total);
                        let _ = progress.send(p);
                    };
                    let job = saved.as_mut().ok_or("扫描未完成，请重新选择文件")?;
                    if let Some(item) = job.items.first() {
                        queued.destination(&if job.uploading {
                            item.remote.clone()
                        } else {
                            item.local.display().to_string()
                        });
                    }
                    match &resolved {
                        FileSession::Sftp(session) => {
                            run_job_checkpointed(
                                session,
                                job,
                                &report,
                                &cancel,
                                &checkpoint,
                                limiter,
                            )
                            .await?;
                        }
                        FileSession::Scp => {
                            queued.set_protocol("SCP");
                            run_job_scp(
                                &binding,
                                job,
                                &report,
                                &cancel,
                                &checkpoint,
                                limiter,
                            )
                            .await?;
                        }
                    }
                    delete_job(&*state.lock().map_err(|e| e.to_string())?, &scope, &job.id)?;
                    Ok(Some(format!("{} 项", job.done)))
                }
                .await
                .map_err(|e: String| match saved.as_ref() {
                    Some(job) => format!(
                        "已完成 {}/{} 项（已完成项保留）：{e}",
                        job.done,
                        job.items.len()
                    ),
                    None => e,
                });
                if let FileSession::Sftp(session) = resolved {
                    let _ = session.close().await;
                }
                inner
            }
            .await;
            queued.finish(
                &*state.lock().map_err(|e| e.to_string())?,
                work.as_ref().err().map(String::as_str),
                cancel.is_cancelled() || matches!(work, Ok(None)),
            )?;
            work
        }
        .await;
        let _ = transfers.finish(&task_id);
        return result;
    }

    // New transfer: collect native file-picker selection BEFORE registering in the transfer
    // queue or opening the long-lived transfer SFTP channel, so cancelled pickers never
    // pollute `transfer_records` with "cancelled" rows and queued jobs never pin SSH slots.
    let uploading = direction != "download";
    enum NewSelection {
        UploadFiles(Vec<(PathBuf, String)>),
        UploadFolder(PathBuf, String),
        Download {
            local: PathBuf,
            remote: String,
            destination: String,
        },
    }
    let selection = match direction.as_str() {
        "upload" => {
            let files = if let Some(paths) = paths {
                if paths.len() > MAX_ITEMS {
                    return Err("拖入项目过多".into());
                }
                paths
            } else {
                let Some(files) = rfd::AsyncFileDialog::new()
                    .set_title("选择上传文件（可多选）")
                    .pick_files()
                    .await
                else {
                    return Ok(None);
                };
                files.into_iter().map(|f| f.path().to_path_buf()).collect()
            };
            let mut entries = Vec::new();
            let mut names = HashSet::new();
            for file in files {
                let name = file
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or("无法读取文件名")?
                    .to_string();
                if !names.insert(name.clone()) {
                    return Err(format!("所选文件存在同名项：{name}"));
                }
                entries.push((file, name));
            }
            if entries.is_empty() {
                return Ok(None);
            }
            NewSelection::UploadFiles(entries)
        }
        "upload-folder" => {
            let Some(folder) = rfd::AsyncFileDialog::new()
                .set_title("选择上传文件夹（包含子目录，不跟随符号链接）")
                .pick_folder()
                .await
            else {
                return Ok(None);
            };
            let name = folder
                .path()
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or("不能上传文件系统根目录")?;
            NewSelection::UploadFolder(folder.path().to_path_buf(), name.to_string())
        }
        _ => {
            let name = name.ok_or("请选择文件或目录")?;
            // Short-lived probe session only to resolve canonical path & remote file type;
            // immediately closed before blocking on the native OS save dialog.
            let (remote, is_dir, is_file) = match resolve_session(&mgr, &sid, &binding).await? {
                FileSession::Sftp(probe) => {
                    let probe_res = async {
                        let canon = resolve_remote_dir(&probe, &dir).await?;
                        let remote = child_path(&canon, &name)?;
                        let meta = bounded(probe.symlink_metadata(&remote)).await?;
                        Ok::<_, String>((remote, meta.file_type().is_dir(), meta.file_type().is_file()))
                    }
                    .await;
                    let _ = probe.close().await;
                    probe_res?
                }
                FileSession::Scp => {
                    let canon = scp::canonicalize(&binding.handle, &dir, binding.user.as_deref()).await?;
                    let remote = child_path(&canon, &name)?;
                    let meta = scp::stat(&binding.handle, &remote, binding.user.as_deref())
                        .await?
                        .ok_or("远端目标不存在")?;
                    (remote, meta.is_dir(), meta.is_file())
                }
            };
            let local = if is_dir {
                let Some(parent) = rfd::AsyncFileDialog::new()
                    .set_title("选择保存位置（目录冲突使用当前传输选项）")
                    .pick_folder()
                    .await
                else {
                    return Ok(None);
                };
                local_child(parent.path(), &name)?
            } else if is_file {
                let Some(file) = rfd::AsyncFileDialog::new()
                    .set_title("另存为（请选择新文件名）")
                    .set_file_name(&name)
                    .save_file()
                    .await
                else {
                    return Ok(None);
                };
                file.path().to_path_buf()
            } else {
                return Err("不传输符号链接或特殊文件".into());
            };
            let destination = local.display().to_string();
            NewSelection::Download {
                local,
                remote,
                destination,
            }
        }
    };

    let task_id = next_transfer_id();
    let job = Arc::new(tokio::sync::Mutex::new(None));
    let cancel = CancellationToken::new();
    transfers.register(
        &sid,
        &scope,
        task_id.clone(),
        Arc::clone(&job),
        cancel.clone(),
        None,
    )?;

    let result = async {
        let initial_dest = match &selection {
            NewSelection::Download { destination, .. } => destination.clone(),
            _ => dir.clone(),
        };
        let record = crate::transfer_queue::Record::new(
            task_id.clone(),
            scope.clone(),
            server,
            account,
            if should_use_scp(&binding) { "SCP" } else { "SFTP" },
            if uploading { "upload" } else { "download" },
            initial_dest.clone(),
        );
        let id = record.id.clone();
        let queued = queue.begin(
            &*state.lock().map_err(|e| e.to_string())?,
            record,
            &sid,
            cancel.clone(),
        )?;
        let limiter = Some(queue.limiter_for(&id));
        let work = async {
            let _ = progress.send(BatchProgress {
                transferred: 0,
                total: 0,
                items_done: 0,
                items_total: 0,
                current_path: initial_dest,
                phase: "queued",
            });
            // Wait for queue slot BEFORE opening the transfer SFTP SSH channel.
            let _slots = queue.acquire(&host_key, &cancel).await?;
            let resolved = resolve_session(&mgr, &sid, &binding).await?;
            let mut saved = job.lock().await;
            let inner = async {
                let checkpoint = |j: &TransferJob| {
                    let store = state.lock().map_err(|e| e.to_string())?;
                    save_job(&store, &scope, j)?;
                    queued.save(&store)
                };
                let report = |p: BatchProgress| {
                    queued.progress(p.phase, p.transferred, p.total, p.items_done, p.items_total);
                    let _ = progress.send(p);
                };
                let (roots, destination) = match selection {
                    NewSelection::UploadFiles(entries) => {
                        let canon = match &resolved {
                            FileSession::Sftp(session) => resolve_remote_dir(session, &dir).await?,
                            FileSession::Scp => {
                                scp::canonicalize(&binding.handle, &dir, binding.user.as_deref()).await?
                            }
                        };
                        let mut roots = Vec::with_capacity(entries.len());
                        for (file, name) in entries {
                            roots.push((file, child_path(&canon, &name)?));
                        }
                        (roots, canon)
                    }
                    NewSelection::UploadFolder(folder, name) => {
                        let canon = match &resolved {
                            FileSession::Sftp(session) => resolve_remote_dir(session, &dir).await?,
                            FileSession::Scp => {
                                scp::canonicalize(&binding.handle, &dir, binding.user.as_deref()).await?
                            }
                        };
                        let remote = child_path(&canon, &name)?;
                        (vec![(folder, remote.clone())], remote)
                    }
                    NewSelection::Download {
                        local,
                        remote,
                        destination,
                    } => (vec![(local, remote)], destination),
                };
                let _ = progress.send(BatchProgress {
                    transferred: 0,
                    total: 0,
                    items_done: 0,
                    items_total: 0,
                    current_path: destination.clone(),
                    phase: "scanning",
                });
                let mut items = match &resolved {
                    FileSession::Sftp(session) => tokio::select! {
                        r = plan_transfer(session, roots, uploading) => r?,
                        _ = cancel.cancelled() => return Err("已取消扫描，请重新选择".into()),
                    },
                    FileSession::Scp => tokio::select! {
                        r = plan_transfer_scp(&binding, roots, uploading) => r?,
                        _ = cancel.cancelled() => return Err("已取消扫描，请重新选择".into()),
                    },
                };
                match &resolved {
                    FileSession::Sftp(session) => tokio::select! {
                        r = resolve_conflicts(session, &mut items, uploading, conflict.unwrap_or_default()) => r?,
                        _ = cancel.cancelled() => return Err("已取消扫描".into()),
                    },
                    FileSession::Scp => tokio::select! {
                        r = resolve_conflicts_scp(&binding, &mut items, uploading, conflict.unwrap_or_default()) => r?,
                        _ = cancel.cancelled() => return Err("已取消扫描".into()),
                    },
                };
                *saved = Some(new_job(items, uploading));
                let job = saved.as_mut().unwrap();
                job.id = id.clone();
                queued.destination(&destination);
                if matches!(resolved, FileSession::Scp) {
                    queued.set_protocol("SCP");
                }
                transfers.set_persistent_id(&task_id, job.id.clone())?;
                report(BatchProgress {
                    transferred: 0,
                    total: job
                        .items
                        .iter()
                        .try_fold(0u64, |n, i| n.checked_add(i.size))
                        .ok_or("传输大小超出范围")?,
                    items_done: 0,
                    items_total: job.items.len(),
                    current_path: destination.clone(),
                    phase: "transferring",
                });
                checkpoint(job)?;
                match &resolved {
                    FileSession::Sftp(session) => {
                        run_job_checkpointed(session, job, &report, &cancel, &checkpoint, limiter)
                            .await?;
                    }
                    FileSession::Scp => {
                        run_job_scp(&binding, job, &report, &cancel, &checkpoint, limiter).await?;
                    }
                }
                delete_job(&*state.lock().map_err(|e| e.to_string())?, &scope, &job.id)?;
                Ok(Some(format!("{} 项 → {destination}", job.items.len())))
            }
            .await
            .map_err(|e: String| match saved.as_ref() {
                Some(job) => format!(
                    "已完成 {}/{} 项（已完成项保留）：{e}",
                    job.done,
                    job.items.len()
                ),
                None => e,
            });
            if let FileSession::Sftp(session) = resolved {
                let _ = session.close().await;
            }
            inner
        }
        .await;
        queued.finish(
            &*state.lock().map_err(|e| e.to_string())?,
            work.as_ref().err().map(String::as_str),
            cancel.is_cancelled() || matches!(work, Ok(None)),
        )?;
        work
    }
    .await;
    let _ = transfers.finish(&task_id);
    result
}

async fn resolve_remote_dir(session: &SftpSession, dir: &str) -> Result<String, String> {
    let raw_dir = dir.trim();
    let expanded_dir = if raw_dir.is_empty() || raw_dir == "~" {
        ".".to_string()
    } else if let Some(rest) = raw_dir.strip_prefix("~/") {
        let home = bounded(session.canonicalize(".")).await?;
        format!("{}/{}", home.trim_end_matches('/'), rest)
    } else {
        raw_dir.to_string()
    };
    bounded(session.canonicalize(&expanded_dir)).await
}

async fn remote_file_snapshot_scp(
    binding: &Binding,
    remote: &str,
) -> Result<Option<FileSnapshot>, String> {
    let Some(meta) = scp::stat(&binding.handle, remote, binding.user.as_deref()).await? else {
        return Ok(None);
    };
    if !meta.is_file() && !meta.is_dir() {
        return Err("目标包含符号链接或特殊文件，已停止".into());
    }
    Ok(Some(FileSnapshot {
        size: meta.size,
        modified: meta.modified,
        permissions: meta.permissions.map(|m| m & 0o777),
        directory: meta.is_dir(),
    }))
}

async fn file_snapshot_scp(
    binding: &Binding,
    local: &Path,
    remote: &str,
    local_side: bool,
) -> Result<Option<FileSnapshot>, String> {
    if local_side {
        local_file_snapshot(local).await
    } else {
        remote_file_snapshot_scp(binding, remote).await
    }
}

async fn plan_transfer_scp(
    binding: &Binding,
    roots: Vec<(PathBuf, String)>,
    uploading: bool,
) -> Result<Vec<TransferItem>, String> {
    let mut queue: VecDeque<_> = roots
        .into_iter()
        .map(|(local, remote)| (local, remote, 0usize))
        .collect();
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    let user = binding.user.as_deref();

    while let Some((local, remote, depth)) = queue.pop_front() {
        if depth > MAX_DEPTH || items.len() + queue.len() >= MAX_ITEMS {
            return Err("目录过大：每次最多 10,000 项、64 层，请分批传输".into());
        }
        if !seen.insert((local.clone(), remote.clone())) {
            return Err(format!("重复文件路径：{remote}"));
        }
        let (directory, regular, size) = if uploading {
            let meta = tokio::fs::symlink_metadata(&local)
                .await
                .map_err(|e| format!("{}：{e}", local.display()))?;
            (meta.is_dir(), meta.is_file(), meta.len())
        } else {
            let meta = scp::stat(&binding.handle, &remote, user)
                .await?
                .ok_or_else(|| format!("远端路径不存在：{remote}"))?;
            (meta.is_dir(), meta.is_file(), meta.size)
        };
        if !directory && !regular {
            return Err(format!(
                "不传输符号链接或特殊文件：{}",
                if uploading {
                    local.display().to_string()
                } else {
                    remote
                }
            ));
        }
        if directory {
            if uploading {
                let mut dir = tokio::fs::read_dir(&local)
                    .await
                    .map_err(|e| e.to_string())?;
                while let Some(entry) = dir.next_entry().await.map_err(|e| e.to_string())? {
                    if items.len() + queue.len() + 1 >= MAX_ITEMS {
                        return Err("目录超过 10,000 项，请分批传输".into());
                    }
                    let name = entry
                        .file_name()
                        .into_string()
                        .map_err(|_| "不支持非 UTF-8 文件名")?;
                    queue.push_back((entry.path(), child_path(&remote, &name)?, depth + 1));
                }
            } else {
                let (_, entries) = scp::list_dir_entries(&binding.handle, &remote, user).await?;
                for entry in entries {
                    if items.len() + queue.len() + 1 >= MAX_ITEMS {
                        return Err("目录超过 10,000 项，请分批传输".into());
                    }
                    queue.push_back((
                        local_child(&local, &entry.name)?,
                        child_path(&remote, &entry.name)?,
                        depth + 1,
                    ));
                }
            }
        }
        items.push(TransferItem {
            source: file_snapshot_scp(binding, &local, &remote, uploading).await?,
            local,
            remote,
            directory,
            size: if directory { 0 } else { size },
            ..Default::default()
        });
    }
    Ok(items)
}

async fn resolve_conflicts_scp(
    binding: &Binding,
    items: &mut [TransferItem],
    uploading: bool,
    policy: ConflictPolicy,
) -> Result<(), String> {
    for item in items {
        let existing = file_snapshot_scp(binding, &item.local, &item.remote, !uploading).await?;
        if let Some(existing) = existing {
            if policy == ConflictPolicy::Abort {
                return Err(format!(
                    "目标已存在：{}。请在传输选项选择合并跳过或覆盖并保留备份。",
                    item.remote
                ));
            }
            if existing.directory != item.directory {
                return Err(format!("文件与目录类型冲突：{}", item.remote));
            }
            if item.directory {
                item.merge = true;
            } else if policy == ConflictPolicy::Skip {
                item.skip = true;
            } else {
                item.existing = Some(existing);
            }
        }
    }
    Ok(())
}

async fn prepare_replace_scp(
    binding: &Binding,
    item: &TransferItem,
    uploading: bool,
    temp: &str,
) -> Result<(), String> {
    let Some(expected) = &item.existing else {
        return Ok(());
    };
    let backup = format!("{temp}.bak");
    let local_backup = item.local.with_file_name(&backup);
    let found = file_snapshot_scp(binding, &item.local, &item.remote, !uploading).await?;
    let saved = file_snapshot_scp(binding, &local_backup, &backup, !uploading).await?;
    if saved.is_some() {
        if found.is_none() && saved.as_ref() == Some(expected) {
            return Ok(());
        }
        return Err(format!("覆盖步骤状态待核实；备份已保留：{backup}"));
    }
    if found.as_ref() != Some(expected) {
        return Err("目标在扫描后已变化，未覆盖".into());
    }
    if uploading {
        scp::rename_no_clobber(&binding.handle, &item.remote, &backup, binding.user.as_deref())
            .await?;
    } else {
        move_local_no_clobber_with(
            &item.local,
            &local_backup,
            true,
            tokio::fs::hard_link(&item.local, &local_backup),
        )
        .await?;
    }
    Ok(())
}

async fn restore_after_publish_failure_scp(
    binding: &Binding,
    item: &TransferItem,
    uploading: bool,
    temp: &str,
    error: String,
) -> String {
    if item.existing.is_none() {
        return error;
    }
    let backup = format!("{temp}.bak");
    let restored = if uploading {
        scp::rename_no_clobber(&binding.handle, &backup, &item.remote, binding.user.as_deref())
            .await
    } else {
        let local_backup = item.local.with_file_name(&backup);
        move_local_no_clobber_with(
            &local_backup,
            &item.local,
            false,
            tokio::fs::hard_link(&local_backup, &item.local),
        )
        .await
    };
    match restored {
        Ok(()) => format!("{error}；原文件已恢复，请核实后重新发起传输"),
        Err(e) => format!("{error}；原文件恢复失败（{e}），备份保留：{backup}"),
    }
}

async fn run_job_scp(
    binding: &Binding,
    job: &mut TransferJob,
    report: &impl Fn(BatchProgress),
    cancel: &CancellationToken,
    checkpoint: &impl Fn(&TransferJob) -> Result<(), String>,
    limiter: Option<Arc<BandwidthLimiter>>,
) -> Result<(), String> {
    let total = job
        .items
        .iter()
        .try_fold(0u64, |n, i| n.checked_add(i.size))
        .ok_or("传输大小超出范围")?;
    let mut transferred: u64 = job.items[..job.done].iter().map(|i| i.size).sum();
    let user = binding.user.as_deref();

    while job.done < job.items.len() {
        if cancel.is_cancelled() {
            return Err("已取消传输，断点保留；可重试继续".into());
        }
        let index = job.done;
        let item = job.items[index].clone();
        if item.skip {
            job.done += 1;
            checkpoint(job)?;
            transferred += item.size;
            continue;
        }
        let on_item_progress = |item_transferred: u64, _item_total: u64| {
            report(BatchProgress {
                transferred: transferred + item_transferred,
                total,
                items_done: index,
                items_total: job.items.len(),
                current_path: item.remote.clone(),
                phase: "transferring",
            });
        };
        on_item_progress(0, item.size);

        if item.directory {
            if item.merge {
                if !file_snapshot_scp(binding, &item.local, &item.remote, !job.uploading)
                    .await?
                    .is_some_and(|m| m.directory)
                {
                    return Err("合并目标目录已变化".into());
                }
            } else if job.uploading {
                scp::mkdir_strict(&binding.handle, &item.remote, user).await?;
            } else {
                tokio::fs::create_dir(&item.local)
                    .await
                    .map_err(|e| e.to_string())?;
            }
        } else {
            let name = format!(".conch-{}-{index}.part", job.id);
            if job.uploading {
                let (parent, _) = item.remote.rsplit_once('/').ok_or("远端路径无父目录")?;
                let backup_base = child_path(if parent.is_empty() { "/" } else { parent }, &name)?;
                // A prior publish may have succeeded before the SSH reply or unlink was received.
                // Never reopen the same staging inode for writing on a retry.
                let temp = format!("{backup_base}.{}", next_transfer_id());
                let mode = item
                    .source
                    .as_ref()
                    .and_then(|s| s.permissions)
                    .unwrap_or(0o644);
                if let Err(e) = scp::upload_file_with_limiter(
                    &binding.handle,
                    &item.local,
                    &temp,
                    mode,
                    &on_item_progress,
                    limiter.clone(),
                    cancel,
                    user,
                )
                .await
                {
                    let _ = scp::remove(&binding.handle, &temp, false, user).await;
                    return Err(format!("{}：{e}", item.remote));
                }
                if let Some(attrs) = &item.source {
                    if let Some(perms) = attrs.permissions {
                        let _ = scp::chmod(&binding.handle, &temp, perms, user).await;
                    }
                }
                if let Err(e) = prepare_replace_scp(binding, &item, true, &backup_base).await {
                    let _ = scp::remove(&binding.handle, &temp, false, user).await;
                    return Err(e);
                }
                if let Err(e) =
                    scp::publish_staged_file(&binding.handle, &temp, &item.remote, user).await
                {
                    let _ = scp::remove(&binding.handle, &temp, false, user).await;
                    return Err(
                        restore_after_publish_failure_scp(binding, &item, true, &backup_base, e).await,
                    );
                }
            } else {
                let local_temp = item.local.with_file_name(&name);
                scp::download_file_to_path_with_limiter(
                    &binding.handle,
                    &item.remote,
                    &local_temp,
                    Some(item.size),
                    &on_item_progress,
                    limiter.clone(),
                    cancel,
                    user,
                )
                .await
                .map_err(|e| format!("{}：{e}", item.remote))?;
                if let Some(attrs) = &item.source {
                    let _ = preserve_local_metadata(&local_temp, attrs).await;
                }
                prepare_replace_scp(binding, &item, false, &name).await?;
                if let Err(e) = publish_local(&local_temp, &item.local).await {
                    let _ = tokio::fs::remove_file(&local_temp).await;
                    return Err(restore_after_publish_failure_scp(
                        binding,
                        &item,
                        false,
                        &name,
                        format!("发布文件失败：{e}"),
                    )
                    .await);
                }
            }
        }
        transferred += item.size;
        job.done += 1;
        checkpoint(job)?;
        report(BatchProgress {
            transferred,
            total,
            items_done: job.done,
            items_total: job.items.len(),
            current_path: item.remote.clone(),
            phase: "transferring",
        });
    }

    if !job.uploading {
        for item in job.items.iter().rev().filter(|i| i.directory && !i.merge) {
            if let Some(attrs) = &item.source {
                let _ = preserve_local_metadata(&item.local, attrs).await;
            }
        }
    }
    report(BatchProgress {
        transferred,
        total,
        items_done: job.done,
        items_total: job.items.len(),
        current_path: String::new(),
        phase: "complete",
    });
    Ok(())
}
