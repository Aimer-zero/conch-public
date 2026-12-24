import { useState } from "react";
import { RefreshCw } from "lucide-react";
import { ipc } from "../../lib/ipc";
import { Select } from "../Select";

const outcomes = {
  confirmed: "证据一致",
  followup: "需要跟进",
  blocked: "复查受阻",
};
const options = Object.entries(outcomes).map(([value, label]) => ({ value, label }));

type Review = {
  seq: number;
  member: string;
  name: string;
  version: number;
  outcome: keyof typeof outcomes;
  note: string;
  updated: number;
};

export type IncidentReviewPage = {
  revision: number;
  own: Review | null;
  items: Review[];
  next: number | null;
};

export function KubernetesIncidentReviews({
  incident,
  revision,
  initial,
  disabled,
}: {
  incident: string;
  revision: number;
  initial: IncidentReviewPage;
  disabled: boolean;
}) {
  const [page, setPage] = useState(initial);
  const [editing, setEditing] = useState(false);
  const [outcome, setOutcome] = useState(initial.own?.outcome ?? "");
  const [note, setNote] = useState(initial.own?.note ?? "");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const path = `/v1/incident-reviews/${incident}`;
  const dirty = outcome !== (page.own?.outcome ?? "") || note.trim() !== (page.own?.note ?? "");
  const readOnly = pending || disabled;

  function resetDraft(own: Review | null) {
    setOutcome(own?.outcome ?? "");
    setNote(own?.note ?? "");
  }

  async function request(method: "GET" | "POST", before?: number) {
    if (readOnly) return;
    setPending(true);
    setError("");
    setNotice("");
    try {
      const next = await ipc.teamRequest<IncidentReviewPage>(
        method,
        before === undefined ? path : `${path}?before=${before}`,
        method === "POST" ? { revision, version: page.own?.version ?? 0, outcome, note: note.trim() } : null,
      );
      if (next.revision !== revision) throw new Error("交接版本已更新，请重新读取交接。");
      if (before !== undefined) {
        setPage((previous) => ({ ...previous, items: [...previous.items, ...next.items], next: next.next }));
        return;
      }
      setPage(next);
      if (method === "POST") {
        resetDraft(next.own);
        setEditing(false);
        setNotice("已记录你的复查结论。");
      } else if (editing && dirty) {
        setNotice("已刷新最新结论并保留草稿，请核对后保存。");
      } else {
        resetDraft(next.own);
      }
    } catch (reason) {
      setError(String(reason));
    } finally {
      setPending(false);
    }
  }

  const items = page.own
    ? [page.own, ...page.items.filter((item) => item.member !== page.own?.member)]
    : page.items;
  return (
    <section aria-label="团队复查结论" className="space-y-2 rounded border border-edge bg-bg p-3">
      <div className="flex flex-wrap items-center gap-2">
        <h4 className="mr-auto font-medium">团队复查结论</h4>
        <button
          type="button"
          className="toolbar-button"
          disabled={readOnly}
          onClick={() => void request("GET")}
        >
          <RefreshCw size={13} aria-hidden="true" />
          刷新结论
        </button>
        {!editing && (
          <button
            type="button"
            className="toolbar-button"
            disabled={readOnly}
            onClick={() => {
              resetDraft(page.own);
              setNotice("");
              setEditing(true);
            }}
          >
            {page.own ? "编辑我的结论" : "记录复查结论"}
          </button>
        )}
      </div>
      {error && (
        <p role="alert" className="break-words text-danger">
          {error}
        </p>
      )}
      {notice && (
        <p role="status" className="text-weak">
          {notice}
        </p>
      )}
      {!items.length && <p className="text-weak">暂无成员结论。</p>}
      {!!items.length && (
        <ul aria-label="成员结论" className="max-h-44 divide-y divide-edge overflow-auto">
          {items.map((item) => (
            <li key={item.seq} className="space-y-1 py-2">
              <p className="flex flex-wrap items-center gap-x-2 break-words">
                <span className="font-medium">
                  {item.name}
                  {item.member === page.own?.member ? "（我）" : ""}
                </span>
                <span className={item.outcome === "confirmed" ? "text-ok" : "text-warn"}>
                  {outcomes[item.outcome]}
                </span>
                <time className="text-weak" dateTime={new Date(item.updated * 1000).toISOString()}>
                  {new Date(item.updated * 1000).toLocaleString()}
                </time>
              </p>
              {item.note && <p className="whitespace-pre-wrap break-words text-weak">{item.note}</p>}
            </li>
          ))}
        </ul>
      )}
      {page.next !== null && (
        <button
          type="button"
          disabled={readOnly}
          className="toolbar-button"
          onClick={() => void request("GET", page.next ?? undefined)}
        >
          加载更多结论
        </button>
      )}
      {editing && (
        <form
          aria-label="填写复查结论"
          className="space-y-2 border-t border-edge pt-2"
          onSubmit={(event) => {
            event.preventDefault();
            if (outcome && dirty) void request("POST");
          }}
        >
          <Select
            aria-label="复查结论"
            value={outcome}
            valueLabel="选择复查结论"
            options={options}
            disabled={readOnly}
            onValueChange={(value) => setOutcome(value as keyof typeof outcomes)}
          />
          <label className="block text-weak">
            复查备注（选填）
            <textarea
              aria-label="复查备注"
              className="mt-1 w-full resize-y rounded border border-edge bg-panel px-2.5 py-1.5 text-xs"
              rows={2}
              maxLength={1000}
              disabled={readOnly}
              value={note}
              onChange={(event) => setNote(event.target.value)}
            />
          </label>
          <div className="flex flex-wrap items-center gap-2">
            <button
              type="submit"
              className="toolbar-button bg-accent/15 text-accent"
              disabled={readOnly || !outcome || !dirty}
            >
              {pending ? "处理中…" : "保存结论"}
            </button>
            <button
              type="button"
              className="toolbar-button"
              disabled={pending}
              onClick={() => {
                resetDraft(page.own);
                setError("");
                setNotice("");
                setEditing(false);
              }}
            >
              取消
            </button>
            <p className="text-weak">结论随当前交接版本保存，团队成员可见。</p>
          </div>
        </form>
      )}
    </section>
  );
}
