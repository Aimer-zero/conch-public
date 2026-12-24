import { useEffect, useRef, useState } from "react";
import { Keyboard, X } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { matchKubeAliases, resolveKubeAlias } from "../../lib/kubeKeyboard";

interface Props {
  mode: "command" | "filter";
  initialFilter?: string;
  onSelectResource: (resource: string) => void;
  onFilterChange: (text: string) => void;
  onClose: () => void;
}

export function KubernetesKeyboardBar({
  mode,
  initialFilter = "",
  onSelectResource,
  onFilterChange,
  onClose,
}: Props) {
  const { t } = useI18n();
  const [value, setValue] = useState(mode === "filter" ? initialFilter : "");
  const inputRef = useRef<HTMLInputElement>(null);
  useEffect(() => {
    inputRef.current?.focus();
  }, [mode]);

  const matches = mode === "command" ? matchKubeAliases(value) : [];

  return (
    <div
      role="region"
      aria-label={mode === "command" ? t("kube.keyboard.jump") : t("kube.keyboard.filter")}
      className="fixed inset-x-0 bottom-6 z-50 mx-auto w-full max-w-xl rounded-lg border border-accent/50 bg-panel/95 p-2.5 text-xs shadow-2xl backdrop-blur"
    >
      <div className="flex items-center gap-2">
        <Keyboard size={14} className="shrink-0 text-accent" aria-hidden="true" />
        <span className="font-mono font-bold text-accent">{mode === "command" ? ":" : "/"}</span>
        <input
          ref={inputRef}
          aria-label={mode === "command" ? t("kube.keyboard.alias") : t("kube.keyboard.query")}
          className="min-w-0 flex-1 bg-transparent font-mono text-xs text-neutral-100 outline-none placeholder:text-weak"
          placeholder={mode === "command" ? t("kube.keyboard.jumpHint") : t("kube.keyboard.filterHint")}
          value={value}
          onChange={(e) => {
            setValue(e.target.value);
            if (mode === "filter") onFilterChange(e.target.value);
          }}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              onClose();
            } else if (e.key === "Enter") {
              e.preventDefault();
              if (mode === "command") {
                const target = resolveKubeAlias(value);
                if (target) onSelectResource(target);
              }
              onClose();
            }
          }}
        />
        <button
          type="button"
          className="toolbar-button"
          aria-label={t("kube.keyboard.close")}
          onClick={onClose}
        >
          <X size={13} />
        </button>
      </div>
      {mode === "command" && matches.length > 0 && (
        <div className="mt-2 flex flex-wrap gap-1 border-t border-edge/60 pt-2">
          {matches.map((m) => (
            <button
              key={m.resource}
              type="button"
              className="rounded border border-edge bg-raised px-2 py-0.5 font-mono text-[11px] text-neutral-200 hover:border-accent hover:text-accent"
              onClick={() => {
                onSelectResource(m.resource);
                onClose();
              }}
            >
              :{m.aliases[0]} <span className="text-weak">{m.label}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
