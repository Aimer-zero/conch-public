import { useI18n } from "../../lib/i18n";
import {
  Fragment,
  useId,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ComponentProps,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from "react";
import { ChevronDown, ChevronUp, ChevronsLeft, ChevronsRight, Search, WrapText, X } from "lucide-react";
import {
  compileLogMatcher,
  findRegexMatches,
  sliceSpans,
  type HighlightSpan,
} from "../../lib/kubeLogEnhance";

export function useKubernetesTextFind(text: string) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [useRegex, setUseRegex] = useState(false);
  const [position, setPosition] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const mark = useRef<HTMLElement>(null);
  const compiled = useMemo(
    () => (open && query ? compileLogMatcher(query, useRegex) : { regex: null, error: null }),
    [open, query, useRegex],
  );
  const matches = useMemo(() => {
    if (!open || !query || !compiled.regex) return [];
    return findRegexMatches(text, compiled.regex, 5000);
  }, [open, query, compiled.regex, text]);
  const count = matches.length;
  const index = count ? position % count : 0;
  const active = matches[index];
  useLayoutEffect(() => {
    if (open) input.current?.focus();
  }, [open]);
  useLayoutEffect(() => {
    mark.current?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [active?.start, active?.end, index]);

  function show() {
    if (open) input.current?.focus();
    else setOpen(true);
  }
  function close() {
    setOpen(false);
    trigger.current?.focus();
  }
  function move(step: number) {
    if (count) setPosition((index + step + count) % count);
  }
  function onKeyDown(event: KeyboardEvent) {
    if (event.nativeEvent.isComposing) return;
    if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "f") {
      event.preventDefault();
      event.stopPropagation();
      show();
    }
    if (open && event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      close();
    }
  }
  function highlight(value: string, offset = 0, extra?: { query: string; useRegex: boolean }): ReactNode {
    const lineEnd = offset + value.length;
    const spans: HighlightSpan[] = [];

    if (extra?.query.trim()) {
      const extraCompiled = compileLogMatcher(extra.query, extra.useRegex);
      if (extraCompiled.regex) {
        spans.push(...findRegexMatches(value, extraCompiled.regex));
      }
    }

    if (open && query && matches.length) {
      for (const m of matches) {
        if (m.end <= offset) continue;
        if (m.start >= lineEnd) break;
        const localStart = Math.max(0, m.start - offset);
        const localEnd = Math.min(value.length, m.end - offset);
        if (localEnd > localStart) {
          const isActive = !!active && m.start === active.start && m.end === active.end;
          spans.push({ start: localStart, end: localEnd, active: isActive });
        }
      }
    }

    if (!spans.length) return value;
    const segments = sliceSpans(value, spans);
    const hasActiveFind = open && Boolean(query) && Boolean(active);
    let activeAssigned = false;
    const rendered = segments.map((seg) => {
      if (!seg.match) return <Fragment key={seg.start}>{seg.text}</Fragment>;
      if (seg.active && !activeAssigned) {
        activeAssigned = true;
        return (
          <mark key={seg.start} ref={mark} className="kube-log-match-active scroll-mt-10">
            {seg.text}
          </mark>
        );
      }
      if (hasActiveFind) {
        return (
          <span key={seg.start} className="kube-log-match">
            {seg.text}
          </span>
        );
      }
      return (
        <mark key={seg.start} className="kube-log-match">
          {seg.text}
        </mark>
      );
    });
    if (extra?.query.trim() && segments.length > 1) {
      return (
        <>
          <span className="sr-only select-none">{value}</span>
          <span aria-hidden="true">{rendered}</span>
        </>
      );
    }
    return <>{rendered}</>;
  }
  return {
    open,
    query,
    useRegex,
    regexError: compiled.error,
    count,
    index,
    active,
    input,
    trigger,
    show,
    close,
    move,
    onKeyDown,
    highlight,
    toggleRegex: () => {
      setUseRegex((v) => !v);
      setPosition(0);
    },
    change: (value: string) => {
      setQuery(value);
      setPosition(0);
    },
  };
}

export function KubernetesTextFindControls({
  find,
  label,
}: {
  find: ReturnType<typeof useKubernetesTextFind>;
  label: string;
}) {
  const { t } = useI18n();
  return (
    <div
      role="group"
      aria-label={label}
      className="flex min-w-0 flex-wrap items-center gap-1"
      onKeyDown={find.onKeyDown}
    >
      <button
        ref={find.trigger}
        type="button"
        className="toolbar-button"
        aria-expanded={find.open}
        onClick={find.open ? find.close : find.show}
        title={`${label} · ⌘F / Ctrl+F`}
      >
        <Search size={14} aria-hidden="true" />
        {label}
      </button>
      {find.open && (
        <div
          className={`kube-search-control flex min-w-0 items-center rounded border bg-raised px-1 ${find.regexError ? "border-danger" : "border-edge"}`}
        >
          <input
            ref={find.input}
            type="search"
            aria-label={t("kube.logControls.queryLabel", { label })}
            placeholder={find.useRegex ? t("kube.logControls.regexPlaceholder") : t("editor.enterQuery")}
            spellCheck={false}
            maxLength={512}
            className="min-w-0 w-36 bg-transparent px-1 py-1 text-xs"
            value={find.query}
            onChange={(event) => find.change(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && !event.nativeEvent.isComposing) {
                event.preventDefault();
                find.move(event.shiftKey ? -1 : 1);
              }
            }}
          />
          <button
            type="button"
            className={`toolbar-button font-mono text-[11px] ${find.useRegex ? "bg-accent/15 text-accent" : ""}`}
            aria-label={t("kube.logControls.regex")}
            aria-pressed={find.useRegex}
            title={t("kube.logControls.toggleRegex")}
            onClick={find.toggleRegex}
          >
            .*
          </button>
          {find.query && (
            <button
              type="button"
              className="toolbar-button"
              aria-label={t("kube.logControls.clearFind")}
              title={t("kube.logControls.clearFind")}
              onClick={() => {
                find.change("");
                find.show();
              }}
            >
              <X size={12} aria-hidden="true" />
            </button>
          )}
          <span role="status" className="min-w-10 text-center tabular-nums text-weak">
            {find.count ? find.index + 1 : 0} / {find.count}
          </span>
          <button
            type="button"
            className="toolbar-button"
            disabled={!find.count}
            onClick={() => find.move(-1)}
            aria-label={t("editor.previousMatch")}
            title={t("editor.previousMatch")}
          >
            <ChevronUp size={14} aria-hidden="true" />
          </button>
          <button
            type="button"
            className="toolbar-button"
            disabled={!find.count}
            onClick={() => find.move(1)}
            aria-label={t("editor.nextMatch")}
            title={t("editor.nextMatch")}
          >
            <ChevronDown size={14} aria-hidden="true" />
          </button>
          <button
            type="button"
            className="toolbar-button"
            aria-label={t("editor.closeFind")}
            title={t("editor.closeFind")}
            onClick={find.close}
          >
            <X size={14} aria-hidden="true" />
          </button>
        </div>
      )}
      {find.open && find.regexError && (
        <span role="alert" className="text-[11px] text-danger">
          {t("kube.logControls.invalidRegex", { error: find.regexError })}
        </span>
      )}
    </div>
  );
}

export function KubernetesSearchableLog({ text, ...output }: ComponentProps<"pre"> & { text: string }) {
  const { t } = useI18n();
  const find = useKubernetesTextFind(text);
  return (
    <KubernetesLogText
      {...output}
      onKeyDown={find.onKeyDown}
      controls={<KubernetesTextFindControls find={find} label={t("kube.logControls.find")} />}
    >
      {find.highlight(text)}
    </KubernetesLogText>
  );
}

export function useKubernetesLogScroll(area: RefObject<HTMLElement | null>, content: unknown) {
  const [wrap, setWrap] = useState(false);
  const [overflow, setOverflow] = useState(0);
  const [offset, setOffset] = useState(0);

  function syncHorizontalScroll() {
    const element = area.current;
    if (!element) return;
    setOverflow(Math.max(0, element.scrollWidth - element.clientWidth));
    setOffset(Math.round(element.scrollLeft));
  }
  useLayoutEffect(() => {
    if (!wrap) syncHorizontalScroll();
  }, [content, wrap]);
  useLayoutEffect(() => {
    const element = area.current;
    if (wrap || !element) return;
    // WebKit can deliver Shift+wheel as a vertical delta for a regular mouse.
    const onWheel = (event: WheelEvent) => {
      if (
        !event.shiftKey ||
        event.deltaX ||
        !event.deltaY ||
        !event.cancelable ||
        element.scrollWidth <= element.clientWidth
      )
        return;
      event.preventDefault();
      const scale = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? element.clientWidth : 1;
      element.scrollLeft += event.deltaY * scale;
    };
    element.addEventListener("wheel", onWheel, { passive: false });
    const observer =
      typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(syncHorizontalScroll);
    observer?.observe(element);
    return () => {
      observer?.disconnect();
      element.removeEventListener("wheel", onWheel);
    };
  }, [wrap]);

  function scrollTo(value: number) {
    if (!area.current) return;
    area.current.scrollLeft = value;
    setOffset(Math.round(area.current.scrollLeft));
  }
  return { wrap, setWrap, overflow, offset, scrollTo, syncHorizontalScroll };
}

export function KubernetesLogWrap({ scroll }: { scroll: ReturnType<typeof useKubernetesLogScroll> }) {
  const { t } = useI18n();
  return (
    <button
      type="button"
      className="toolbar-button"
      aria-pressed={scroll.wrap}
      onClick={() => scroll.setWrap((value) => !value)}
    >
      <WrapText size={14} aria-hidden="true" />
      {t("kube.logControls.wrap")}
    </button>
  );
}

export function KubernetesLogScrollbar({
  scroll,
  controls,
}: {
  scroll: ReturnType<typeof useKubernetesLogScroll>;
  controls: string;
}) {
  const { t } = useI18n();
  const { wrap, overflow, offset, scrollTo } = scroll;
  if (wrap || !overflow) return null;
  return (
    <div
      role="group"
      aria-label={t("kube.logControls.horizontal")}
      className="flex shrink-0 items-center gap-1 border border-edge bg-raised px-2 text-xs text-neutral-100"
    >
      <span aria-hidden="true" className="shrink-0">
        {t("kube.logControls.scroll")}
      </span>
      <button
        type="button"
        className="toolbar-button shrink-0"
        aria-label={t("kube.logControls.lineStart")}
        title={t("kube.logControls.lineStart")}
        aria-controls={controls}
        onClick={() => scrollTo(0)}
      >
        <ChevronsLeft size={14} aria-hidden="true" />
      </button>
      <input
        type="range"
        min={0}
        max={overflow}
        value={offset}
        aria-label={t("kube.logControls.scroll")}
        aria-controls={controls}
        title={t("kube.logControls.drag")}
        className="kube-log-scrollbar min-w-0 flex-1 cursor-ew-resize touch-none"
        onChange={(event) => scrollTo(event.target.valueAsNumber)}
        onKeyDown={(event) => {
          if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return;
          event.preventDefault();
          if (event.key === "Home") scrollTo(0);
          else if (event.key === "End") scrollTo(overflow);
          else scrollTo(offset + (event.key === "ArrowLeft" ? -48 : 48));
        }}
      />
      <button
        type="button"
        className="toolbar-button shrink-0"
        aria-label={t("kube.logControls.lineEnd")}
        title={t("kube.logControls.lineEnd")}
        aria-controls={controls}
        onClick={() => scrollTo(overflow)}
      >
        <ChevronsRight size={14} aria-hidden="true" />
      </button>
    </div>
  );
}

export function KubernetesLogText({
  ref,
  controls,
  children,
  className,
  onScroll,
  id,
  ...output
}: ComponentProps<"pre"> & { controls: ReactNode }) {
  const area = useRef<HTMLPreElement>(null);
  const scroll = useKubernetesLogScroll(area, children);
  const generatedId = useId();
  const outputId = id ?? generatedId;
  useImperativeHandle(ref, () => area.current!, []);
  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col">
      <div className="mb-1 flex shrink-0 flex-wrap items-center gap-x-2 gap-y-1">
        {controls}
        <KubernetesLogWrap scroll={scroll} />
      </div>
      <KubernetesLogScrollbar scroll={scroll} controls={outputId} />
      <pre
        ref={area}
        {...output}
        id={outputId}
        onScroll={(event) => {
          if (!scroll.wrap) scroll.syncHorizontalScroll();
          onScroll?.(event);
        }}
        className={`kube-log-scroll min-w-0 max-w-full overscroll-x-contain ${scroll.wrap ? "whitespace-pre-wrap [overflow-wrap:anywhere]" : "whitespace-pre"} ${className ?? ""}`}
      >
        {children}
      </pre>
    </div>
  );
}
