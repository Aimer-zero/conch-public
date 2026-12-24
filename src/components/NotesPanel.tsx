import { useEffect, useMemo, useState, type ReactNode } from "react";
import { FileText, Folder, FolderPlus, Plus, Save, Search, Server, Trash2, X } from "lucide-react";
import { useI18n } from "../lib/i18n";
import { useDialog } from "../lib/useDialog";
import { shellParityIpc, type NoteGroup, type NoteRecord } from "../lib/shellParityIpc";
import type { Host } from "../lib/types";
import { useToastStore } from "../stores/toast";
import { Select } from "./Select";

type ViewMode = "edit" | "split" | "preview";

function renderInlineMarkdown(text: string): ReactNode[] {
  const nodes: ReactNode[] = [];
  const re = /(`[^`]+`|\*\*[^*]+\*\*|~~[^~]+~~|\*[^*]+\*|\[([^\]]+)\]\((https?:\/\/[^\s)]+)\))/g;
  let last = 0;
  let idx = 0;
  let m = re.exec(text);
  while (m !== null) {
    if (m.index > last) nodes.push(text.slice(last, m.index));
    const tok = m[0];
    if (tok.startsWith("`")) {
      nodes.push(
        <code
          key={idx++}
          className="rounded border border-edge bg-bg px-1 py-0.5 font-mono text-[11px] text-neutral-100"
        >
          {tok.slice(1, -1)}
        </code>,
      );
    } else if (tok.startsWith("**")) {
      nodes.push(
        <strong key={idx++} className="font-semibold text-neutral-100">
          {tok.slice(2, -2)}
        </strong>,
      );
    } else if (tok.startsWith("~~")) {
      nodes.push(
        <del key={idx++} className="text-weak line-through">
          {tok.slice(2, -2)}
        </del>,
      );
    } else if (tok.startsWith("*")) {
      nodes.push(
        <em key={idx++} className="italic text-neutral-200">
          {tok.slice(1, -1)}
        </em>,
      );
    } else if (m[2] && m[3]) {
      nodes.push(
        <a
          key={idx++}
          href={m[3]}
          target="_blank"
          rel="noopener noreferrer"
          className="text-accent underline decoration-accent/40 hover:decoration-accent"
        >
          {m[2]}
        </a>,
      );
    }
    last = m.index + tok.length;
    m = re.exec(text);
  }
  if (last < text.length) nodes.push(text.slice(last));
  return nodes;
}

function renderMarkdownPreview(md: string): ReactNode[] {
  const lines = md.replace(/\r\n/g, "\n").split("\n");
  const blocks: ReactNode[] = [];
  let inCode = false;
  let codeLines: string[] = [];
  let key = 0;

  const flushCode = () => {
    blocks.push(
      <pre
        key={key++}
        className="my-2 overflow-x-auto rounded-md border border-edge bg-bg p-2.5 font-mono text-[11px] leading-relaxed text-neutral-200"
      >
        <code>{codeLines.join("\n")}</code>
      </pre>,
    );
    codeLines = [];
  };

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (line.trim().startsWith("```")) {
      if (inCode) {
        flushCode();
        inCode = false;
      } else {
        inCode = true;
      }
      continue;
    }
    if (inCode) {
      codeLines.push(line);
      continue;
    }
    if (!line.trim()) {
      blocks.push(<div key={key++} className="h-2" />);
      continue;
    }
    // GFM Table block: header row + separator row `|---|---|`
    if (
      line.includes("|") &&
      i + 1 < lines.length &&
      /^\s*\|?\s*:?-{2,}:?\s*(\|\s*:?-{2,}:?\s*)+\|?\s*$/.test(lines[i + 1])
    ) {
      const splitCells = (row: string) =>
        row
          .trim()
          .replace(/^\|/, "")
          .replace(/\|$/, "")
          .split("|")
          .map((c) => c.trim());
      const headers = splitCells(line);
      i += 2;
      const bodyRows: string[][] = [];
      while (i < lines.length && lines[i].trim() && lines[i].includes("|")) {
        bodyRows.push(splitCells(lines[i]));
        i++;
      }
      i--; // compensate for loop increment
      blocks.push(
        <div key={key++} className="my-2 overflow-x-auto rounded-md border border-edge">
          <table className="w-full border-collapse text-left text-[11px]">
            <thead className="bg-sidebar text-weak">
              <tr>
                {headers.map((h, ci) => (
                  <th
                    key={ci}
                    className="border-b border-r border-edge px-2.5 py-1.5 font-medium last:border-r-0"
                  >
                    {renderInlineMarkdown(h)}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {bodyRows.map((row, ri) => (
                <tr key={ri} className="border-b border-edge/60 last:border-b-0">
                  {headers.map((_, ci) => (
                    <td
                      key={ci}
                      className="border-r border-edge/40 px-2.5 py-1 text-neutral-200 last:border-r-0"
                    >
                      {renderInlineMarkdown(row[ci] ?? "")}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>,
      );
      continue;
    }
    if (/^(-{3,}|\*{3,}|_{3,})$/.test(line.trim())) {
      blocks.push(<hr key={key++} className="my-3 border-edge" />);
    } else if (line.startsWith("### ")) {
      blocks.push(
        <h3 key={key++} className="mt-3 mb-1 text-xs font-semibold text-neutral-100">
          {renderInlineMarkdown(line.slice(4))}
        </h3>,
      );
    } else if (line.startsWith("## ")) {
      blocks.push(
        <h2
          key={key++}
          className="mt-3.5 mb-1.5 border-b border-edge pb-1 text-sm font-semibold text-neutral-100"
        >
          {renderInlineMarkdown(line.slice(3))}
        </h2>,
      );
    } else if (line.startsWith("# ")) {
      blocks.push(
        <h1 key={key++} className="mt-2 mb-2 text-base font-semibold text-white">
          {renderInlineMarkdown(line.slice(2))}
        </h1>,
      );
    } else if (/^[-*]\s+\[([ xX])\]\s+/.test(line)) {
      const checked = /^[-*]\s+\[[xX]\]/.test(line);
      blocks.push(
        <div key={key++} className="ml-2 flex items-start gap-2 text-xs leading-relaxed text-neutral-200">
          <input type="checkbox" readOnly checked={checked} className="mt-1 accent-neutral-400" />
          <span className={checked ? "text-weak line-through" : ""}>
            {renderInlineMarkdown(line.replace(/^[-*]\s+\[[ xX]\]\s+/, ""))}
          </span>
        </div>,
      );
    } else if (/^[-*]\s+/.test(line)) {
      blocks.push(
        <li key={key++} className="ml-4 list-disc text-xs leading-relaxed text-neutral-200">
          {renderInlineMarkdown(line.replace(/^[-*]\s+/, ""))}
        </li>,
      );
    } else if (/^\d+\.\s+/.test(line)) {
      blocks.push(
        <li key={key++} className="ml-4 list-decimal text-xs leading-relaxed text-neutral-200">
          {renderInlineMarkdown(line.replace(/^\d+\.\s+/, ""))}
        </li>,
      );
    } else if (line.startsWith("> ")) {
      blocks.push(
        <blockquote
          key={key++}
          className="my-1.5 border-l-2 border-neutral-500 pl-3 text-xs italic text-neutral-300"
        >
          {renderInlineMarkdown(line.slice(2))}
        </blockquote>,
      );
    } else {
      blocks.push(
        <p key={key++} className="text-xs leading-relaxed text-neutral-200 whitespace-pre-wrap">
          {renderInlineMarkdown(line)}
        </p>,
      );
    }
  }
  if (inCode) flushCode();
  return blocks;
}

export function NotesPanel({ hosts = [] }: { hosts?: Host[] }) {
  const { t } = useI18n();
  const [groups, setGroups] = useState<NoteGroup[]>([]);
  const [notes, setNotes] = useState<NoteRecord[]>([]);
  const [activeGroupId, setActiveGroupId] = useState<string>("__all__");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [viewMode, setViewMode] = useState<ViewMode>("split");
  const [newFolderName, setNewFolderName] = useState("");
  const [addingFolder, setAddingFolder] = useState(false);

  // Active note editor draft
  const [title, setTitle] = useState("");
  const [content, setContent] = useState("");
  const [groupId, setGroupId] = useState("");
  const [hostId, setHostId] = useState<number | null>(null);
  const [tagsText, setTagsText] = useState("");
  const [saving, setSaving] = useState(false);

  const loadAll = async () => {
    try {
      const [gList, nList] = await Promise.all([shellParityIpc.noteGroupList(), shellParityIpc.noteList()]);
      setGroups(gList);
      setNotes(nList);
    } catch (e) {
      useToastStore.getState().push("error", String(e));
    }
  };

  useEffect(() => {
    void loadAll();
  }, []);

  const selectNote = (note: NoteRecord) => {
    // Auto-save dirty draft of the previously selected note so switching never silently discards edits
    if (selectedId && selectedId !== note.id) {
      const prev = notes.find((n) => n.id === selectedId);
      const tags = tagsText
        .split(/[,，]/)
        .map((s) => s.trim())
        .filter(Boolean);
      const dirty =
        prev &&
        (prev.title !== title ||
          prev.content !== content ||
          prev.groupId !== groupId ||
          prev.hostId !== hostId ||
          prev.tags.join(",") !== tags.join(","));
      if (dirty) {
        void shellParityIpc
          .noteSave({
            id: selectedId,
            title: title.trim() || prev.title,
            content,
            plainText: content,
            groupId,
            hostId,
            noteType: "markdown",
            tags,
          })
          .then((saved) => {
            setNotes((list) => list.map((item) => (item.id === saved.id ? saved : item)));
          })
          .catch(() => {});
      }
    }
    setSelectedId(note.id);
    setTitle(note.title);
    setContent(note.content);
    setGroupId(note.groupId);
    setHostId(note.hostId);
    setTagsText(note.tags.join(", "));
  };

  const filteredNotes = useMemo(() => {
    const q = query.trim().toLowerCase();
    return notes.filter((n) => {
      if (activeGroupId !== "__all__" && n.groupId !== activeGroupId) return false;
      if (!q) return true;
      return (
        n.title.toLowerCase().includes(q) ||
        n.content.toLowerCase().includes(q) ||
        n.tags.some((tag) => tag.toLowerCase().includes(q))
      );
    });
  }, [notes, activeGroupId, query]);

  const orderedGroups = useMemo(() => {
    const byParent = new Map<string, typeof groups>();
    const ids = new Set(groups.map((g) => g.id));
    for (const g of groups) {
      const p = g.parentId && ids.has(g.parentId) ? g.parentId : "";
      const list = byParent.get(p) ?? [];
      list.push(g);
      byParent.set(p, list);
    }
    const out: { group: (typeof groups)[number]; depth: number }[] = [];
    const walk = (parentId: string, depth: number) => {
      for (const item of byParent.get(parentId) ?? []) {
        out.push({ group: item, depth });
        if (depth < 5) walk(item.id, depth + 1);
      }
    };
    walk("", 0);
    return out;
  }, [groups]);

  const handleCreateFolder = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!newFolderName.trim()) return;
    try {
      const parentId = activeGroupId !== "__all__" ? activeGroupId : undefined;
      const created = await shellParityIpc.noteGroupSave({
        name: newFolderName.trim(),
        parentId,
      });
      setGroups((prev) => [...prev, created]);
      setActiveGroupId(created.id);
      setNewFolderName("");
      setAddingFolder(false);
    } catch (err) {
      useToastStore.getState().push("error", String(err));
    }
  };

  const handleNewNote = async () => {
    try {
      const created = await shellParityIpc.noteSave({
        title: t("shellParity.notesNewNote"),
        content: "# " + t("shellParity.notesNewNote") + "\n\n",
        groupId: activeGroupId === "__all__" ? "" : activeGroupId,
        noteType: "markdown",
      });
      setNotes((prev) => [created, ...prev]);
      selectNote(created);
    } catch (err) {
      useToastStore.getState().push("error", String(err));
    }
  };

  const handleSave = async () => {
    if (!selectedId || !title.trim()) return;
    setSaving(true);
    try {
      const tags = tagsText
        .split(/[,，]/)
        .map((s) => s.trim())
        .filter(Boolean);
      const saved = await shellParityIpc.noteSave({
        id: selectedId,
        title: title.trim(),
        content,
        plainText: content,
        groupId,
        hostId,
        noteType: "markdown",
        tags,
      });
      setNotes((prev) => prev.map((n) => (n.id === saved.id ? saved : n)));
      useToastStore.getState().push("success", t("hosts.save"));
    } catch (err) {
      useToastStore.getState().push("error", String(err));
    } finally {
      setSaving(false);
    }
  };

  const handleDeleteNote = async (id: string) => {
    try {
      await shellParityIpc.noteDelete(id);
      setNotes((prev) => prev.filter((n) => n.id !== id));
      if (selectedId === id) {
        setSelectedId(null);
        setTitle("");
        setContent("");
      }
    } catch (err) {
      useToastStore.getState().push("error", String(err));
    }
  };

  const hostById = useMemo(() => new Map(hosts.map((h) => [h.id, h])), [hosts]);

  return (
    <div className="grid h-full min-h-0 grid-cols-1 overflow-hidden md:grid-cols-[190px_240px_minmax(0,1fr)]">
      {/* Column 1: Nested Folders */}
      <div className="flex min-h-0 flex-col border-r border-edge bg-sidebar p-2.5">
        <div className="mb-2 flex items-center justify-between">
          <span className="text-[11px] font-semibold uppercase tracking-wide text-weak">
            {t("shellParity.snippetsAllGroups")}
          </span>
          <button
            type="button"
            onClick={() => setAddingFolder((v) => !v)}
            title={t("shellParity.notesNewFolder")}
            aria-label={t("shellParity.notesNewFolder")}
            className="rounded p-1 text-weak hover:bg-raised hover:text-neutral-100"
          >
            <FolderPlus size={13} />
          </button>
        </div>

        {addingFolder && (
          <form onSubmit={(e) => void handleCreateFolder(e)} className="mb-2 flex gap-1">
            <input
              autoFocus
              value={newFolderName}
              onChange={(e) => setNewFolderName(e.target.value)}
              placeholder={t("shellParity.snippetsGroupName")}
              className="conch-input-glass h-7 min-w-0 flex-1 rounded px-2 text-[11px]"
            />
            <button
              type="submit"
              className="rounded bg-neutral-100 px-2 text-[11px] font-medium text-bg hover:bg-white"
            >
              +
            </button>
          </form>
        )}

        <div className="min-h-0 flex-1 space-y-0.5 overflow-y-auto">
          <button
            type="button"
            onClick={() => setActiveGroupId("__all__")}
            className={`flex w-full items-center justify-between rounded-md px-2 py-1.5 text-left text-xs ${
              activeGroupId === "__all__"
                ? "bg-raised font-medium text-neutral-100"
                : "text-neutral-300 hover:bg-white/[0.04]"
            }`}
          >
            <span className="inline-flex items-center gap-1.5 truncate">
              <Folder size={12} className="shrink-0 text-weak" />
              {t("shellParity.snippetsAllGroups")}
            </span>
            <span className="font-mono text-[10px] text-weak">{notes.length}</span>
          </button>

          {orderedGroups.map(({ group: g, depth }) => (
            <div
              key={g.id}
              className="group flex items-center gap-1"
              style={{ paddingLeft: `${depth * 12}px` }}
            >
              <button
                type="button"
                onClick={() => setActiveGroupId(g.id)}
                className={`flex min-w-0 flex-1 items-center justify-between rounded-md px-2 py-1.5 text-left text-xs ${
                  activeGroupId === g.id
                    ? "bg-raised font-medium text-neutral-100"
                    : "text-neutral-300 hover:bg-white/[0.04]"
                }`}
              >
                <span className="inline-flex min-w-0 items-center gap-1.5 truncate">
                  <Folder size={12} className="shrink-0 text-weak" />
                  <span className="truncate">{g.name}</span>
                </span>
                <span className="font-mono text-[10px] text-weak">
                  {notes.filter((n) => n.groupId === g.id).length}
                </span>
              </button>
              <button
                type="button"
                aria-label={t("common.delete")}
                onClick={() =>
                  void shellParityIpc.noteGroupDelete(g.id).then(() => {
                    if (activeGroupId === g.id) setActiveGroupId("__all__");
                    return loadAll();
                  })
                }
                className="rounded p-1 text-weak opacity-0 hover:text-danger group-hover:opacity-100"
              >
                <Trash2 size={11} />
              </button>
            </div>
          ))}
        </div>
      </div>

      {/* Column 2: Notes List */}
      <div className="flex min-h-0 flex-col border-r border-edge bg-panel p-2.5">
        <div className="mb-2 flex items-center gap-1.5">
          <div className="relative min-w-0 flex-1">
            <Search
              size={11}
              className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-weak"
            />
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={t("shellParity.notesSearchPlaceholder")}
              className="conch-input-glass h-7 w-full rounded-md pl-6 pr-2 text-[11px]"
            />
          </div>
          <button
            type="button"
            onClick={() => void handleNewNote()}
            title={t("shellParity.notesNewNote")}
            aria-label={t("shellParity.notesNewNote")}
            className="flex h-7 w-7 shrink-0 items-center justify-center rounded-md bg-neutral-100 text-bg hover:bg-white"
          >
            <Plus size={13} />
          </button>
        </div>
        <div className="min-h-0 flex-1 space-y-1 overflow-y-auto">
          {filteredNotes.map((n) => {
            const boundHost = n.hostId ? hostById.get(n.hostId) : null;
            return (
              <button
                key={n.id}
                type="button"
                onClick={() => selectNote(n)}
                className={`block w-full rounded-md border p-2 text-left transition-colors ${
                  selectedId === n.id
                    ? "border-white/20 bg-raised"
                    : "border-edge/70 bg-bg/60 hover:bg-white/[0.03]"
                }`}
              >
                <div className="flex items-center gap-1.5">
                  <FileText size={11} className="shrink-0 text-weak" />
                  <span className="truncate text-xs font-medium text-neutral-100">{n.title}</span>
                </div>
                <p className="mt-1 line-clamp-2 text-[10.5px] text-weak">{n.content.slice(0, 120)}</p>
                {boundHost && (
                  <span className="mt-1 inline-flex items-center gap-1 rounded bg-panel px-1.5 py-0.5 font-mono text-[9.5px] text-neutral-300">
                    <Server size={9} />
                    {boundHost.alias}
                  </span>
                )}
              </button>
            );
          })}
        </div>
      </div>

      {/* Column 3: Markdown Editor + Live Preview */}
      <div className="flex min-h-0 flex-col bg-bg">
        {!selectedId ? (
          <div className="flex flex-1 flex-col items-center justify-center gap-3 p-6 text-center text-weak">
            <FileText size={24} className="text-neutral-500" />
            <p>{t("shellParity.notesEmpty")}</p>
            <button
              type="button"
              onClick={() => void handleNewNote()}
              className="inline-flex items-center gap-1.5 rounded-md bg-neutral-100 px-3 py-1.5 text-xs font-medium text-bg hover:bg-white"
            >
              <Plus size={12} />
              {t("shellParity.notesNewNote")}
            </button>
          </div>
        ) : (
          <>
            <div className="flex flex-wrap items-center gap-2 border-b border-edge bg-sidebar px-3 py-2">
              <input
                value={title}
                onChange={(e) => setTitle(e.target.value)}
                className="min-w-0 flex-1 bg-transparent text-sm font-semibold text-neutral-100 outline-none"
              />
              <Select
                aria-label={t("shellParity.notesBindHost")}
                className="w-40 !min-h-7 !py-0.5 text-[11px]"
                value={hostId ? String(hostId) : ""}
                onValueChange={(v) => setHostId(v ? Number(v) : null)}
                options={[
                  { value: "", label: t("shellParity.notesNoHost") },
                  ...hosts.map((h) => ({ value: String(h.id), label: h.alias })),
                ]}
              />
              <div className="inline-flex rounded-md border border-edge bg-bg p-0.5 text-[10.5px]">
                {(["edit", "split", "preview"] as const).map((m) => (
                  <button
                    key={m}
                    type="button"
                    onClick={() => setViewMode(m)}
                    className={`rounded px-2 py-0.5 ${
                      viewMode === m
                        ? "bg-raised font-medium text-neutral-100"
                        : "text-weak hover:text-neutral-200"
                    }`}
                  >
                    {m === "edit"
                      ? t("shellParity.notesEdit")
                      : m === "split"
                        ? t("shellParity.notesSplit")
                        : t("shellParity.notesPreview")}
                  </button>
                ))}
              </div>
              <button
                type="button"
                disabled={saving}
                onClick={() => void handleSave()}
                className="inline-flex items-center gap-1 rounded-md bg-neutral-100 px-2.5 py-1 text-[11px] font-medium text-bg hover:bg-white disabled:opacity-40"
              >
                <Save size={11} />
                {saving ? t("common.saving") : t("hosts.save")}
              </button>
              <button
                type="button"
                aria-label={t("common.delete")}
                onClick={() => void handleDeleteNote(selectedId)}
                className="rounded p-1 text-weak hover:bg-raised hover:text-danger"
              >
                <Trash2 size={13} />
              </button>
            </div>
            <div className="flex items-center gap-2 border-b border-edge bg-panel/60 px-3 py-1.5 text-[11px]">
              <span className="text-weak">Tags:</span>
              <input
                value={tagsText}
                onChange={(e) => setTagsText(e.target.value)}
                placeholder="prod, runbook, nginx"
                className="min-w-0 flex-1 bg-transparent font-mono text-[11px] text-neutral-200 outline-none placeholder:text-weak/70"
              />
            </div>
            <div
              className={`min-h-0 flex-1 grid ${
                viewMode === "split" ? "grid-cols-2 divide-x divide-edge" : "grid-cols-1"
              }`}
            >
              {viewMode !== "preview" && (
                <textarea
                  value={content}
                  onChange={(e) => setContent(e.target.value)}
                  spellCheck={false}
                  className="h-full w-full resize-none bg-bg p-4 font-mono text-xs leading-relaxed text-neutral-100 outline-none"
                />
              )}
              {viewMode !== "edit" && (
                <div className="h-full overflow-y-auto bg-panel/30 p-4">{renderMarkdownPreview(content)}</div>
              )}
            </div>
          </>
        )}
      </div>
    </div>
  );
}

export function NotesModal({ hosts = [], onClose }: { hosts?: Host[]; onClose: () => void }) {
  const { t } = useI18n();
  const dialogRef = useDialog(onClose);
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-4 backdrop-blur-sm">
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label={t("shellParity.notesTitle")}
        tabIndex={-1}
        className="flex h-[84vh] w-[1080px] max-w-full flex-col overflow-hidden rounded-xl border border-edge bg-panel text-xs shadow-2xl"
      >
        <div className="flex items-center justify-between border-b border-edge bg-sidebar px-4 py-3">
          <h2 className="text-sm font-semibold text-neutral-100">{t("shellParity.notesTitle")}</h2>
          <button
            type="button"
            onClick={onClose}
            aria-label={t("common.close")}
            className="rounded-md p-1.5 text-weak hover:bg-raised hover:text-neutral-100"
          >
            <X size={14} />
          </button>
        </div>
        <div className="min-h-0 flex-1 overflow-hidden">
          <NotesPanel hosts={hosts} />
        </div>
      </div>
    </div>
  );
}
