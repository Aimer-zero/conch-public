import { useDeferredValue, useLayoutEffect, useMemo, useRef, useState } from "react";
import { diffLines } from "diff";
import { Columns2, EyeOff, RotateCcw, Undo2 } from "lucide-react";
import type { KubeScope } from "../../lib/kube";
import {
  hasManagedFieldsYaml,
  restoreManagedFieldsYaml,
  stripManagedFieldsYaml,
} from "../../lib/kubeYamlUtils";
import { KubernetesTextFindControls, useKubernetesTextFind } from "./KubernetesTextFind";
import { KubeYamlCodeEditor } from "./KubeYamlCodeEditor";

function LocalDiff({ baseline, draft }: { baseline: string; draft: string }) {
  const current = useDeferredValue(draft);
  const changes = useMemo(() => {
    const parts = diffLines(baseline, current, { timeout: 120, maxEditLength: 2000 });
    let originalLine = 1,
      draftLine = 1;
    return parts?.flatMap((part) => {
      const line = part.added ? draftLine : originalLine;
      if (!part.added) originalLine += part.count;
      if (!part.removed) draftLine += part.count;
      return part.added || part.removed ? [{ ...part, line }] : [];
    });
  }, [baseline, current]);

  return (
    <section
      aria-label="YAML 本地差异"
      aria-busy={current !== draft}
      className="min-w-0 overflow-hidden rounded border border-edge bg-bg"
    >
      <h3 className="border-b border-edge px-3 py-2 font-medium">已读取版本与当前草稿</h3>
      <div className="max-h-[46vh] space-y-2 overflow-auto p-2" tabIndex={0} aria-label="变更行">
        {changes === undefined ? (
          <p className="p-1 text-weak">改动较大，无法生成逐行差异。可继续编辑或查看服务端预览。</p>
        ) : changes.length === 0 ? (
          <p className="p-1 text-weak">当前草稿与已读取版本一致。</p>
        ) : (
          changes.map((change) => (
            <div
              key={`${change.added ? "add" : "remove"}-${change.line}`}
              className={`rounded border border-edge ${change.added ? "bg-ok/10 text-ok" : "bg-danger/10 text-danger"}`}
            >
              <p className="border-b border-edge px-2 py-1 tabular-nums">
                {change.added ? "草稿" : "原内容"}第 {change.line} 行 · {change.added ? "新增" : "删除"}{" "}
                {change.count} 行
              </p>
              <pre className="overflow-auto px-2 py-1 font-mono select-text">
                {change.value.endsWith("\n") ? change.value.slice(0, -1) || "\u00a0" : change.value}
              </pre>
            </div>
          ))
        )}
      </div>
    </section>
  );
}

export function KubernetesYamlDraft({
  baseline,
  draft,
  label,
  readOnly,
  scope,
  onChange,
}: {
  baseline: string;
  draft: string;
  label: string;
  readOnly: boolean;
  scope?: KubeScope;
  onChange: (value: string) => void;
}) {
  const [comparing, setComparing] = useState(false);
  const [hideManagedFields, setHideManagedFields] = useState(false);
  const [beforeRestore, setBeforeRestore] = useState<string>();
  const dirty = draft !== baseline;
  const editor = useRef<HTMLTextAreaElement>(null);

  const hasManagedFields = useMemo(
    () => hasManagedFieldsYaml(draft) || hasManagedFieldsYaml(baseline),
    [draft, baseline],
  );
  const strippedDraft = useMemo(() => stripManagedFieldsYaml(draft), [draft]);
  const strippedBaseline = useMemo(() => stripManagedFieldsYaml(baseline), [baseline]);

  const displayedDraft = hideManagedFields ? strippedDraft.cleaned : draft;
  const displayedBaseline = hideManagedFields ? strippedBaseline.cleaned : baseline;

  const find = useKubernetesTextFind(displayedDraft);
  const start = find.active?.start;
  const end = find.active?.end;
  useLayoutEffect(() => {
    const field = editor.current;
    if (!field || start === undefined || end === undefined) return;
    field.setSelectionRange(start, end);
    const leading = displayedDraft.slice(0, start).split("\n");
    const style = getComputedStyle(field);
    field.scrollTop = (leading.length - 1) * (parseFloat(style.lineHeight) || 20) - field.clientHeight / 3;
    const column = leading[leading.length - 1].replace(/\t/g, "        ").length;
    field.scrollLeft = column * (parseFloat(style.fontSize) || 14) * 0.6 - field.clientWidth / 3;
  }, [displayedDraft, start, end]);

  function handleEditorChange(nextVisible: string) {
    setBeforeRestore(undefined);
    if (hideManagedFields && strippedDraft.removed) {
      onChange(restoreManagedFieldsYaml(nextVisible, strippedDraft.removed));
    } else {
      onChange(nextVisible);
    }
  }

  return (
    <>
      <div className="mb-2 flex flex-wrap items-center gap-1">
        <button
          type="button"
          className="toolbar-button"
          aria-pressed={comparing}
          onClick={() => setComparing((value) => !value)}
        >
          <Columns2 size={14} aria-hidden="true" />
          查看差异
        </button>
        <button
          type="button"
          className={`toolbar-button ${hideManagedFields ? "bg-accent/15 text-accent" : ""}`}
          aria-pressed={hideManagedFields}
          disabled={!hasManagedFields && !hideManagedFields}
          title="隐藏 metadata.managedFields 字段以减少噪点，保存或切换回来时自动无损保留"
          onClick={() => setHideManagedFields((value) => !value)}
        >
          <EyeOff size={14} aria-hidden="true" />
          隐藏 managedFields
          {hideManagedFields && strippedDraft.removedLineCount > 0 && (
            <span className="rounded bg-bg px-1 py-0.5 font-mono text-[10px] text-weak">
              -{strippedDraft.removedLineCount}行
            </span>
          )}
        </button>
        <button
          type="button"
          className="toolbar-button"
          disabled={readOnly || !dirty}
          onClick={() => {
            setBeforeRestore(draft);
            onChange(baseline);
          }}
        >
          <RotateCcw size={14} aria-hidden="true" />
          恢复已读取版本
        </button>
        {beforeRestore !== undefined && !dirty && (
          <button
            type="button"
            className="toolbar-button"
            disabled={readOnly}
            onClick={() => {
              onChange(beforeRestore);
              setBeforeRestore(undefined);
            }}
          >
            <Undo2 size={14} aria-hidden="true" />
            撤销恢复
          </button>
        )}
        <KubernetesTextFindControls find={find} label="查找 YAML" />
      </div>
      <div className={comparing ? "grid min-w-0 gap-2 md:grid-cols-2" : "min-w-0"}>
        {comparing && <LocalDiff key="diff" baseline={displayedBaseline} draft={displayedDraft} />}
        <KubeYamlCodeEditor
          key="draft"
          textareaRef={editor}
          ariaLabel={label}
          kubeScope={scope}
          value={displayedDraft}
          onKeyDown={find.onKeyDown}
          onChange={handleEditorChange}
          readOnly={readOnly}
        />
      </div>
    </>
  );
}
