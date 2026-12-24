import { useEffect, useMemo, useRef, useState } from "react";
import { BookOpen, Bot, Copy, Download, Pencil, Plus, Search, Trash2, Upload, X } from "lucide-react";
import { useDialog } from "../../lib/useDialog";
import { exportTextFileWithFallback } from "../../lib/exportTextFile";
import {
  deletePlaybookFromDb,
  exportPlaybooksJson,
  listPlaybooks,
  loadAllPlaybooks,
  parseImportedPlaybooksJson,
  savePlaybookToDb,
  type OpsPlaybook,
  type PlaybookCategory,
} from "../../lib/opsPlaybooks";
import { askAi } from "../../lib/agent/askAi";
import { useToastStore } from "../../stores/toast";
import { Select } from "../Select";
import { RunbookRunnerDialog } from "./RunbookRunnerDialog";

const CATEGORY_LABEL: Record<PlaybookCategory, string> = {
  k8s: "Kubernetes",
  shell: "Shell / Linux",
  docker: "Docker",
  custom: "自定义",
};

const CATEGORY_BADGE: Record<PlaybookCategory, string> = {
  k8s: "border-white/[0.1] bg-white/[0.05] text-neutral-300",
  shell: "border-white/[0.1] bg-white/[0.05] text-neutral-300",
  docker: "border-white/[0.1] bg-white/[0.05] text-neutral-300",
  custom: "border-white/[0.1] bg-white/[0.05] text-neutral-300",
};

export function OpsPlaybookDialog({ sessionId, onClose }: { sessionId?: string; onClose: () => void }) {
  const dialogRef = useDialog(onClose);
  const pushToast = useToastStore((s) => s.push);
  const [activeTab, setActiveTab] = useState<"playbooks" | "runbooks">("playbooks");
  const [items, setItems] = useState<OpsPlaybook[]>(listPlaybooks);
  const [filter, setFilter] = useState<"all" | PlaybookCategory>("all");
  const [query, setQuery] = useState("");
  const [sessionMode, setSessionMode] = useState<"new" | "current">("new");
  const [editing, setEditing] = useState<{ open: boolean; id?: string }>({ open: false });
  const [title, setTitle] = useState("");
  const [category, setCategory] = useState<PlaybookCategory>("custom");
  const [description, setDescription] = useState("");
  const [prompt, setPrompt] = useState("");
  const [busy, setBusy] = useState(false);
  const fileRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    let alive = true;
    void loadAllPlaybooks().then((loaded) => {
      if (alive) setItems(loaded);
    });
    return () => {
      alive = false;
    };
  }, []);

  const visible = useMemo(() => {
    const q = query.trim().toLowerCase();
    return items.filter((p) => {
      if (filter !== "all" && p.category !== filter) return false;
      if (q && !`${p.title} ${p.description} ${p.prompt}`.toLowerCase().includes(q)) return false;
      return true;
    });
  }, [items, filter, query]);

  function openNew() {
    setEditing({ open: true });
    setTitle("");
    setCategory("custom");
    setDescription("");
    setPrompt("");
  }

  function openEdit(p: OpsPlaybook) {
    setEditing({ open: true, id: p.builtin ? undefined : p.id });
    setTitle(p.builtin ? `${p.title}（副本）` : p.title);
    setCategory(p.category);
    setDescription(p.description);
    setPrompt(p.prompt);
  }

  function runPlaybook(p: OpsPlaybook) {
    askAi({ prompt: p.prompt, sessionId, sessionMode });
    onClose();
  }

  async function handleSave(e: React.FormEvent) {
    e.preventDefault();
    if (!title.trim() || !prompt.trim() || busy) return;
    setBusy(true);
    try {
      await savePlaybookToDb({ id: editing.id, title, category, description, prompt });
      setItems(await loadAllPlaybooks());
      setEditing({ open: false });
      setTitle("");
      setDescription("");
      setPrompt("");
      pushToast("success", editing.id ? "剧本已更新" : "自定义剧本已保存");
    } catch (err) {
      pushToast("error", `保存剧本失败：${String(err)}`);
    } finally {
      setBusy(false);
    }
  }

  async function handleDelete(p: OpsPlaybook) {
    if (busy) return;
    setBusy(true);
    try {
      await deletePlaybookFromDb(p.id);
      setItems(await loadAllPlaybooks());
      pushToast("success", `已删除剧本「${p.title}」`);
    } catch (err) {
      pushToast("error", `删除剧本失败：${String(err)}`);
    } finally {
      setBusy(false);
    }
  }

  async function handleExport() {
    const customCount = items.filter((p) => !p.builtin).length;
    if (!customCount) {
      pushToast("error", "暂无可导出的自定义剧本");
      return;
    }
    const json = exportPlaybooksJson(items);
    const res = await exportTextFileWithFallback(
      `conch-playbooks-${Date.now()}.json`,
      json,
      "application/json;charset=utf-8",
    );
    if (res.status === "saved") {
      pushToast("success", `已保存 ${customCount} 条自定义剧本至 ${res.path}`);
    } else if (res.status === "cancelled") {
      return;
    } else if (res.downloaded || res.copied) {
      pushToast(
        "success",
        res.copied
          ? `已导出 ${customCount} 条自定义剧本（已复制到剪贴板）`
          : `已触发下载 ${customCount} 条自定义剧本`,
      );
    } else {
      pushToast("error", "导出自定义剧本失败");
    }
  }

  async function handleImportFile(e: React.ChangeEvent<HTMLInputElement>) {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    setBusy(true);
    try {
      const raw = await file.text();
      const parsed = parseImportedPlaybooksJson(raw);
      if (!parsed.length) {
        pushToast("error", "未在 JSON 文件中找到有效的剧本条目");
        return;
      }
      for (const item of parsed) {
        await savePlaybookToDb(item);
      }
      setItems(await loadAllPlaybooks());
      pushToast("success", `已导入 ${parsed.length} 条自定义剧本`);
    } catch (err) {
      pushToast("error", `导入失败：${String(err)}`);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-4 backdrop-blur-md">
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label="AI 排障剧本库"
        tabIndex={-1}
        className={`conch-glass-modal flex max-h-[86vh] w-full ${activeTab === "runbooks" ? "max-w-4xl" : "max-w-3xl"} flex-col overflow-hidden rounded-xl text-xs`}
      >
        <header className="conch-glass-header flex shrink-0 flex-wrap items-center justify-between gap-2 px-4 py-3">
          <div className="flex flex-wrap items-center gap-3">
            <div className="flex items-center gap-2">
              <BookOpen size={14} className="shrink-0 text-weak" aria-hidden="true" />
              <h2 className="text-sm font-semibold text-neutral-100">AI 排障剧本（Playbook）</h2>
            </div>
            <div
              role="tablist"
              aria-label="剧本类型切换"
              className="conch-glass-bar inline-flex gap-0.5 rounded-lg p-0.5 text-[11px]"
            >
              <button
                type="button"
                role="tab"
                aria-selected={activeTab === "playbooks"}
                onClick={() => setActiveTab("playbooks")}
                className={`rounded-md px-2.5 py-1 transition-colors ${
                  activeTab === "playbooks"
                    ? "bg-white/[0.12] font-medium text-white"
                    : "text-weak hover:text-neutral-200"
                }`}
              >
                快速剧本
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={activeTab === "runbooks"}
                onClick={() => setActiveTab("runbooks")}
                className={`rounded-md px-2.5 py-1 transition-colors ${
                  activeTab === "runbooks"
                    ? "bg-white/[0.12] font-medium text-white"
                    : "text-weak hover:text-neutral-200"
                }`}
              >
                结构化 Runbook 流程
              </button>
            </div>
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            {activeTab === "playbooks" && (
              <>
                <div
                  role="group"
                  aria-label="剧本执行会话模式"
                  className="conch-glass-bar inline-flex gap-0.5 rounded-lg p-0.5 text-[11px]"
                >
                  <button
                    type="button"
                    onClick={() => setSessionMode("new")}
                    className={`rounded-md px-2 py-0.5 transition-colors ${
                      sessionMode === "new"
                        ? "bg-white/[0.12] font-medium text-white"
                        : "text-weak hover:text-neutral-200"
                    }`}
                  >
                    新开会话
                  </button>
                  <button
                    type="button"
                    onClick={() => setSessionMode("current")}
                    className={`rounded-md px-2 py-0.5 transition-colors ${
                      sessionMode === "current"
                        ? "bg-white/[0.12] font-medium text-white"
                        : "text-weak hover:text-neutral-200"
                    }`}
                  >
                    当前会话
                  </button>
                </div>
                <input
                  ref={fileRef}
                  type="file"
                  accept=".json,application/json"
                  className="hidden"
                  onChange={(e) => void handleImportFile(e)}
                />
                <button
                  type="button"
                  className="toolbar-button"
                  disabled={busy}
                  onClick={() => fileRef.current?.click()}
                  title="从 JSON 导入自定义剧本"
                >
                  <Upload size={12} aria-hidden="true" />
                  导入
                </button>
                <button
                  type="button"
                  className="toolbar-button"
                  disabled={busy}
                  onClick={() => void handleExport()}
                  title="导出自定义剧本为 JSON"
                >
                  <Download size={12} aria-hidden="true" />
                  导出
                </button>
                <button
                  type="button"
                  className="inline-flex items-center gap-1 rounded-lg border border-white/[0.14] bg-white/[0.07] px-2.5 py-1 text-xs font-medium text-neutral-100 transition-colors hover:border-white/[0.24] hover:bg-white/[0.12] hover:text-white"
                  onClick={() => (editing.open ? setEditing({ open: false }) : openNew())}
                >
                  <Plus size={13} aria-hidden="true" />
                  {editing.open ? "取消" : "新建剧本"}
                </button>
              </>
            )}
            <button type="button" className="toolbar-button" aria-label="关闭排障剧本" onClick={onClose}>
              <X size={15} aria-hidden="true" />
            </button>
          </div>
        </header>

        {activeTab === "runbooks" ? (
          <RunbookRunnerDialog embedded sessionId={sessionId} onClose={onClose} />
        ) : (
          <>
            {editing.open && (
              <form
                onSubmit={(e) => void handleSave(e)}
                className="shrink-0 space-y-2.5 border-b border-white/[0.07] bg-white/[0.02] px-5 py-4"
              >
                <div className="grid gap-2.5 sm:grid-cols-2">
                  <input
                    aria-label="剧本名称"
                    required
                    value={title}
                    onChange={(e) => setTitle(e.currentTarget.value)}
                    placeholder="剧本名称（如：Redis 慢查询排查）"
                    className="conch-input-glass rounded-lg px-3 py-1.5 text-xs text-neutral-100 placeholder:text-neutral-500"
                  />
                  <Select
                    aria-label="剧本分类"
                    className="w-full"
                    value={category}
                    disabled={busy}
                    onValueChange={(v) => setCategory(v as PlaybookCategory)}
                    options={[
                      { value: "k8s", label: "Kubernetes" },
                      { value: "shell", label: "Shell / Linux" },
                      { value: "docker", label: "Docker" },
                      { value: "custom", label: "自定义" },
                    ]}
                  />
                </div>
                <input
                  aria-label="简短说明"
                  value={description}
                  onChange={(e) => setDescription(e.currentTarget.value)}
                  placeholder="简短说明适用场景"
                  className="conch-input-glass w-full rounded-lg px-3 py-1.5 text-xs text-neutral-100 placeholder:text-neutral-500"
                />
                <textarea
                  aria-label="排查指令 Prompt"
                  required
                  value={prompt}
                  onChange={(e) => setPrompt(e.currentTarget.value)}
                  placeholder="输入要发送给 AI Agent 的标准化排查流程..."
                  className="conch-input-glass min-h-16 w-full rounded-lg px-3 py-2 text-xs text-neutral-100 placeholder:text-neutral-500"
                />
                <div className="flex justify-end gap-2">
                  <button
                    type="button"
                    className="inline-flex items-center justify-center gap-1.5 rounded-lg border border-white/[0.1] bg-white/[0.04] px-3 py-1.5 text-xs text-neutral-200 transition-colors hover:border-white/[0.18] hover:bg-white/[0.09]"
                    onClick={() => setEditing({ open: false })}
                  >
                    取消
                  </button>
                  <button
                    type="submit"
                    disabled={busy}
                    className="inline-flex items-center justify-center gap-1.5 rounded-md bg-neutral-100 px-4 py-1.5 text-xs font-medium text-bg transition-colors hover:bg-white disabled:opacity-40"
                  >
                    {editing.id ? "更新剧本" : "保存剧本"}
                  </button>
                </div>
              </form>
            )}

            <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-white/[0.06] bg-white/[0.015] px-5 py-2.5">
              <div className="flex flex-wrap gap-1">
                {(["all", "k8s", "shell", "docker", "custom"] as const).map((cat) => (
                  <button
                    key={cat}
                    type="button"
                    className={`rounded-md border px-2.5 py-1 text-[11px] transition-colors ${
                      filter === cat
                        ? "border-white/[0.18] bg-white/[0.1] font-medium text-white"
                        : "border-transparent text-weak hover:bg-white/[0.05] hover:text-neutral-200"
                    }`}
                    onClick={() => setFilter(cat)}
                  >
                    {cat === "all" ? "全部" : CATEGORY_LABEL[cat]}
                  </button>
                ))}
              </div>
              <div className="relative">
                <Search
                  size={12}
                  className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-weak"
                  aria-hidden="true"
                />
                <input
                  type="search"
                  value={query}
                  onChange={(e) => setQuery(e.currentTarget.value)}
                  placeholder="搜索剧本..."
                  aria-label="搜索排障剧本"
                  className="conch-input-glass h-7 w-44 rounded-lg pr-2 pl-7 text-xs text-neutral-100 placeholder:text-neutral-500"
                />
              </div>
            </div>

            <div className="min-h-0 flex-1 overflow-y-auto bg-transparent p-4">
              <div className="grid gap-3 sm:grid-cols-2">
                {visible.map((p) => (
                  <article
                    key={p.id}
                    className="conch-glass-card conch-glass-card-hover flex flex-col justify-between gap-3 rounded-lg p-4"
                  >
                    <div>
                      <div className="flex items-start justify-between gap-2">
                        <h3 className="font-semibold text-neutral-100">{p.title}</h3>
                        <span
                          className={`shrink-0 rounded-full border px-2 py-0.5 text-[10px] font-medium ${CATEGORY_BADGE[p.category]}`}
                        >
                          {CATEGORY_LABEL[p.category]}
                        </span>
                      </div>
                      {p.description && (
                        <p className="mt-1.5 text-[11px] leading-relaxed text-weak">{p.description}</p>
                      )}
                    </div>
                    <div className="flex items-center justify-between gap-2 border-t border-white/[0.06] pt-2.5">
                      <button
                        type="button"
                        className="inline-flex items-center gap-1.5 rounded-lg border border-white/[0.14] bg-white/[0.07] px-2.5 py-1 text-[11px] font-medium text-neutral-100 transition-colors hover:border-white/[0.24] hover:bg-white/[0.12] hover:text-white"
                        onClick={() => runPlaybook(p)}
                      >
                        <Bot size={12} aria-hidden="true" />
                        一键运行
                      </button>
                      <div className="flex items-center gap-0.5">
                        <button
                          type="button"
                          className="rounded-md p-1.5 text-weak transition-colors hover:bg-white/[0.06] hover:text-neutral-100"
                          title={p.builtin ? "复制为自定义剧本" : "编辑剧本"}
                          aria-label={p.builtin ? `复制剧本 ${p.title}` : `编辑剧本 ${p.title}`}
                          onClick={() => openEdit(p)}
                        >
                          {p.builtin ? (
                            <Copy size={12} aria-hidden="true" />
                          ) : (
                            <Pencil size={12} aria-hidden="true" />
                          )}
                        </button>
                        {!p.builtin && (
                          <button
                            type="button"
                            className="rounded-md p-1.5 text-weak transition-colors hover:bg-danger/10 hover:text-danger"
                            aria-label={`删除剧本 ${p.title}`}
                            onClick={() => void handleDelete(p)}
                          >
                            <Trash2 size={13} aria-hidden="true" />
                          </button>
                        )}
                      </div>
                    </div>
                  </article>
                ))}
              </div>
            </div>
          </>
        )}
      </div>
    </div>
  );
}
