import { useState } from "react";
import { createPortal } from "react-dom";
import { useDialog } from "../../lib/useDialog";
import { Select, type SelectOption } from "../Select";

const edit = "@edit-namespaces";
const manual = "@manual-namespace";
export function KubernetesNamespaceSelect({
  options,
  namespace,
  selected,
  onChange,
  onChangeMultiple,
  disabled,
}: {
  options: SelectOption[];
  namespace: string;
  selected: string[];
  onChange: (name: string) => void;
  onChangeMultiple?: (items: string[]) => void;
  disabled: boolean;
}) {
  const [open, setOpen] = useState<"multiple" | "manual">();
  const names = [...new Set([...options.map((option) => option.value).filter(Boolean), ...selected])].sort();
  const actions = [...options, { value: manual, label: "输入命名空间…" }];
  if (onChangeMultiple) actions.push({ value: edit, label: "选择多个命名空间…" });
  return (
    <div title={selected.length ? selected.join(", ") : undefined}>
      <Select
        aria-label="命名空间"
        className="w-40 min-w-0 max-w-full"
        value={selected.length ? "@multiple" : namespace}
        valueLabel={selected.length ? `${selected.length} 个命名空间` : undefined}
        options={actions}
        searchLabel="搜索命名空间"
        disabled={disabled}
        onValueChange={(value) => {
          if (value === manual) setOpen("manual");
          else if (value === edit) setOpen("multiple");
          else onChange(value);
        }}
      />
      {open === "manual" && (
        <ManualNamespaceDialog
          disabled={disabled}
          onClose={() => setOpen(undefined)}
          onApply={(name) => {
            setOpen(undefined);
            onChange(name);
          }}
        />
      )}
      {open === "multiple" && onChangeMultiple && (
        <NamespaceDialog
          options={names}
          selected={selected.length ? selected : namespace ? [namespace] : []}
          disabled={disabled}
          onClose={() => setOpen(undefined)}
          onApply={(items) => {
            setOpen(undefined);
            if (items.length === 1) onChange(items[0]);
            else onChangeMultiple(items);
          }}
        />
      )}
    </div>
  );
}

function ManualNamespaceDialog({
  disabled,
  onApply,
  onClose,
}: {
  disabled: boolean;
  onApply: (name: string) => void;
  onClose: () => void;
}) {
  const [value, setValue] = useState("");
  const dialog = useDialog(onClose);
  const name = value.trim();
  const valid = name.length <= 63 && /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/.test(name);
  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-3">
      <div
        ref={dialog}
        role="dialog"
        aria-modal="true"
        aria-label="输入命名空间"
        tabIndex={-1}
        className="w-full max-w-sm rounded border border-edge bg-panel shadow-xl"
      >
        <form
          onSubmit={(event) => {
            event.preventDefault();
            if (valid && !disabled) onApply(name);
          }}
        >
          <div className="space-y-2 p-3 text-xs">
            <h2 className="text-sm font-semibold">输入命名空间</h2>
            <label className="block">
              命名空间名称
              <input
                className="mt-1.5 w-full rounded border border-edge bg-raised px-2 py-1.5"
                value={value}
                onChange={(event) => setValue(event.target.value)}
                autoComplete="off"
                spellCheck={false}
                aria-invalid={!!name && !valid}
              />
            </label>
            {!!name && !valid && (
              <p role="status" className="text-warn">
                使用小写字母、数字或连字符，首尾为字母或数字，最多 63 个字符。
              </p>
            )}
          </div>
          <div className="flex justify-end gap-2 border-t border-edge px-3 py-2 text-xs">
            <button type="button" className="toolbar-button" onClick={onClose}>
              取消
            </button>
            <button type="submit" className="toolbar-button text-accent" disabled={disabled || !valid}>
              使用命名空间
            </button>
          </div>
        </form>
      </div>
    </div>,
    document.body,
  );
}

function NamespaceDialog({
  options,
  selected,
  disabled,
  onApply,
  onClose,
}: {
  options: string[];
  selected: string[];
  disabled: boolean;
  onApply: (items: string[]) => void;
  onClose: () => void;
}) {
  const [draft, setDraft] = useState(selected);
  const [query, setQuery] = useState("");
  const dialog = useDialog(onClose);
  const shown = options.filter((item) => item.includes(query.trim().toLowerCase()));
  return createPortal(
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/60 p-3">
      <div
        ref={dialog}
        role="dialog"
        aria-modal="true"
        aria-label="选择命名空间"
        tabIndex={-1}
        className="flex max-h-[80vh] w-full max-w-sm flex-col rounded border border-edge bg-panel shadow-xl"
      >
        <div className="space-y-2 border-b border-edge p-3">
          <h2 className="text-sm font-semibold">选择命名空间</h2>
          <input
            type="search"
            aria-label="筛选命名空间"
            placeholder="筛选命名空间"
            className="w-full rounded border border-edge bg-raised px-2 py-1.5 text-xs"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
          />
        </div>
        <div className="min-h-0 flex-1 overflow-auto px-3 py-1 text-xs">
          {shown.map((name) => (
            <label key={name} className="flex min-h-8 cursor-pointer items-center gap-2 break-all">
              <input
                type="checkbox"
                checked={draft.includes(name)}
                onChange={(event) =>
                  setDraft((values) =>
                    event.target.checked ? [...values, name] : values.filter((value) => value !== name),
                  )
                }
              />
              {name}
            </label>
          ))}
          {!shown.length && <p className="py-2 text-weak">没有匹配的命名空间</p>}
        </div>
        <div className="flex items-center justify-end gap-2 border-t border-edge px-3 py-2 text-xs">
          <span className="mr-auto text-weak">已选 {draft.length} 个</span>
          <button type="button" className="toolbar-button" onClick={onClose}>
            取消
          </button>
          <button
            type="button"
            className="toolbar-button text-accent"
            disabled={disabled || !draft.length}
            onClick={() => onApply(draft)}
          >
            应用
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
