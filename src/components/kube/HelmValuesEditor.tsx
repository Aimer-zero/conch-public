import { useEffect, useMemo, useRef, useState } from "react";
import { ChevronDown, ChevronUp, Search } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { findMatchesInText } from "../sftp/RemoteEditorSurface";
import { KubeYamlCodeEditor, type KubeYamlCodeEditorProps } from "./KubeYamlCodeEditor";

export function HelmValuesEditor(props: KubeYamlCodeEditorProps) {
  const { t } = useI18n();
  const text = useRef<HTMLTextAreaElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState("");
  const [index, setIndex] = useState(0);
  const matches = useMemo(
    () => findMatchesInText(props.value.replace(/\r\n/g, "\n"), query, false),
    [props.value, query],
  );
  const current = Math.min(index, Math.max(0, matches.length - 1));
  useEffect(() => {
    if (!matches.length || !text.current) return;
    const hit = matches[current];
    const el = text.current;
    el.setSelectionRange(hit.start, hit.end);
    const lineHeight = parseFloat(getComputedStyle(el).lineHeight) || 20;
    el.scrollTop = Math.max(0, hit.line * lineHeight - el.clientHeight / 3);
    const highlight = el.parentElement?.querySelector("mark");
    if (highlight) {
      const left = highlight.getBoundingClientRect().left - el.getBoundingClientRect().left;
      if (left < 0 || left >= el.clientWidth - 40) el.scrollLeft += left - el.clientWidth / 3;
    }
  }, [matches, current]);
  function jump(to: number) {
    if (matches.length) setIndex((to + matches.length) % matches.length);
  }
  return (
    <div
      className="min-w-0 space-y-1"
      onKeyDown={(event) => {
        if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "f") {
          event.preventDefault();
          event.stopPropagation();
          search.current?.focus();
          search.current?.select();
        }
      }}
    >
      <div className="flex items-center gap-1 text-xs">
        <Search size={14} aria-hidden="true" className="shrink-0 text-weak" />
        <input
          ref={search}
          type="search"
          aria-label={t("kube.findValues")}
          placeholder={t("kube.findValues")}
          className="min-w-0 flex-1 rounded border border-edge bg-bg px-2 py-1.5"
          value={query}
          onChange={(event) => {
            setQuery(event.target.value);
            setIndex(0);
          }}
          onKeyDown={(event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              jump(event.shiftKey ? current - 1 : current + 1);
            }
          }}
        />
        {query && (
          <span className="font-mono text-weak" role="status">
            {matches.length ? current + 1 : 0}/{matches.length}
          </span>
        )}
        <button
          type="button"
          className="toolbar-button"
          disabled={!matches.length}
          aria-label={t("kube.prevHit")}
          onClick={() => jump(current - 1)}
        >
          <ChevronUp size={14} />
        </button>
        <button
          type="button"
          className="toolbar-button"
          disabled={!matches.length}
          aria-label={t("kube.nextHit")}
          onClick={() => jump(current + 1)}
        >
          <ChevronDown size={14} />
        </button>
      </div>
      <KubeYamlCodeEditor
        {...props}
        textareaRef={text}
        activeMatch={matches[current]}
        heightClass="h-[clamp(16rem,53vh,54rem)]"
      />
    </div>
  );
}
