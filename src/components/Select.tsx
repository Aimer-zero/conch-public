import {
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
} from "react";
import { createPortal } from "react-dom";
import { Check, ChevronDown } from "lucide-react";
import { useI18nStore } from "../lib/i18n";

export interface SelectOption {
  value: string;
  label: string;
  disabled?: boolean;
}
interface Props {
  value: string;
  options: SelectOption[];
  onValueChange: (value: string) => void;
  "aria-label": string;
  disabled?: boolean;
  className?: string;
  searchLabel?: string;
  valueLabel?: string;
}

export function Select({
  value,
  options,
  onValueChange,
  "aria-label": label,
  disabled,
  className = "",
  searchLabel,
  valueLabel,
}: Props) {
  const id = useId();
  const trigger = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const searchInput = useRef<HTMLInputElement>(null);
  const search = useRef({ text: "", time: 0 });
  const pointerExpanded = useRef<boolean | null>(null);
  const [open, setOpen] = useState(false);
  const [activeValue, setActiveValue] = useState(value);
  const [query, setQuery] = useState("");
  const [position, setPosition] = useState<CSSProperties>({});
  const locale = useI18nStore((s) => s.locale);
  const placeholderText = locale === "en" ? "Select…" : "请选择";
  const emptyOptionsText = locale === "en" ? "No matching options" : "没有匹配的选项";
  const selected = options.find((option) => option.value === value);
  const visible = options.filter((option) =>
    option.label.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase()),
  );
  const enabled = visible.filter((option) => !option.disabled);
  const active =
    enabled.find((option) => option.value === activeValue) ??
    enabled.find((option) => option.value === value) ??
    enabled[0];
  const activeIndex = visible.findIndex((option) => option.value === active?.value);
  const hasOptions = options.some((option) => !option.disabled);
  const expanded = open && !disabled && hasOptions;
  const unavailable = () => trigger.current?.matches(":disabled") || !hasOptions;

  function show() {
    if (unavailable()) return;
    setQuery("");
    setActiveValue(value);
    search.current = { text: "", time: 0 };
    setOpen(true);
  }

  function choose(option: SelectOption) {
    if (unavailable() || option.disabled) return;
    setOpen(false);
    trigger.current?.focus();
    if (option.value !== value) onValueChange(option.value);
  }

  useEffect(() => {
    if (disabled || !hasOptions) setOpen(false);
  }, [disabled, hasOptions]);
  useEffect(() => {
    if (expanded && searchLabel) searchInput.current?.focus();
  }, [expanded, searchLabel]);
  useLayoutEffect(() => {
    if (!expanded) return;
    function place() {
      const button = trigger.current!;
      const rect = button.getBoundingClientRect();
      const gap = 6,
        margin = 8;
      const below = window.innerHeight - rect.bottom - gap - margin;
      const above = rect.top - gap - margin;
      const upward = below < Math.min(280, options.length * 34 + (searchLabel ? 42 : 8)) && above > below;
      const width = Math.min(Math.max(rect.width, 180), window.innerWidth - margin * 2);
      setPosition({
        width,
        left: Math.max(margin, Math.min(rect.left, window.innerWidth - width - margin)),
        ...(upward ? { bottom: window.innerHeight - rect.top + gap } : { top: rect.bottom + gap }),
        maxHeight: Math.max(0, Math.min(280, upward ? above : below)),
        fontSize: getComputedStyle(button).fontSize,
      });
    }
    function onScroll(event: Event) {
      if (!menu.current?.contains(event.target as Node)) place();
    }
    place();
    window.addEventListener("resize", place);
    window.addEventListener("scroll", onScroll, true);
    const observer = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(place);
    observer?.observe(trigger.current!);
    return () => {
      window.removeEventListener("resize", place);
      window.removeEventListener("scroll", onScroll, true);
      observer?.disconnect();
    };
  }, [expanded, options.length, searchLabel]);

  useEffect(() => {
    if (expanded)
      document.getElementById(`${id}-option-${activeIndex}`)?.scrollIntoView?.({ block: "nearest" });
  }, [expanded, activeIndex, id]);

  useEffect(() => {
    if (!expanded) return;
    function outside(event: PointerEvent) {
      if (!trigger.current?.contains(event.target as Node) && !menu.current?.contains(event.target as Node))
        setOpen(false);
    }
    const close = () => setOpen(false);
    document.addEventListener("pointerdown", outside, true);
    window.addEventListener("blur", close);
    return () => {
      document.removeEventListener("pointerdown", outside, true);
      window.removeEventListener("blur", close);
    };
  }, [expanded]);

  function onKeyDown(event: KeyboardEvent<HTMLElement>) {
    if (unavailable()) return;
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    pointerExpanded.current = null;
    const key = event.key;
    if (key === "Tab") {
      setOpen(false);
      return;
    }
    if (key === "Escape") {
      if (expanded) {
        event.preventDefault();
        event.stopPropagation();
        setOpen(false);
        trigger.current?.focus();
      }
      return;
    }
    if (event.currentTarget === searchInput.current && !["ArrowDown", "ArrowUp", "Enter"].includes(key))
      return;
    if (["ArrowDown", "ArrowUp", "Home", "End", "Enter", " "].includes(key)) {
      event.preventDefault();
      event.stopPropagation();
      if (!expanded) {
        show();
        if (key === "Home" || key === "End")
          setActiveValue(enabled[key === "Home" ? 0 : enabled.length - 1].value);
      } else if (key === "Enter" || key === " ") {
        if (active) choose(active);
      } else {
        const index = enabled.findIndex((option) => option.value === active?.value);
        const next =
          key === "Home"
            ? 0
            : key === "End"
              ? enabled.length - 1
              : Math.max(0, Math.min(enabled.length - 1, index + (key === "ArrowDown" ? 1 : -1)));
        if (enabled[next]) setActiveValue(enabled[next].value);
      }
    } else if (key.length === 1 && !event.ctrlKey && !event.metaKey && !event.altKey) {
      if (searchLabel && !expanded) {
        event.preventDefault();
        show();
        setQuery(key);
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      const now = Date.now();
      const previous = now - search.current.time < 700 ? search.current.text : "";
      const text = previous + key.toLocaleLowerCase();
      search.current = { text, time: now };
      const prefix = [...text].every((char) => char === text[0]) ? text[0] : text;
      const start = enabled.findIndex((option) => option.value === (expanded ? active?.value : value));
      const offset = prefix.length === 1 ? 1 : 0;
      const ordered = [...enabled.slice(start + offset), ...enabled.slice(0, start + offset)];
      const match = ordered.find((option) => option.label.toLocaleLowerCase().startsWith(prefix));
      setOpen(true);
      if (match) setActiveValue(match.value);
    }
  }

  const listbox = { id: `${id}-listbox`, role: "listbox", "aria-label": label };
  const items = visible.map((option, index) => (
    <div
      key={option.value}
      id={`${id}-option-${index}`}
      role="option"
      aria-selected={option.value === value}
      aria-disabled={option.disabled || undefined}
      data-active={!option.disabled && option.value === active?.value}
      className="conch-select-option"
      onPointerMove={() => {
        if (!option.disabled) setActiveValue(option.value);
      }}
      onClick={(event) => {
        event.preventDefault();
        event.stopPropagation();
        choose(option);
      }}
    >
      <span>{option.label}</span>
      <Check size={14} aria-hidden="true" className={option.value === value ? "" : "invisible"} />
    </div>
  ));

  return (
    <>
      <button
        ref={trigger}
        type="button"
        role="combobox"
        aria-label={label}
        aria-haspopup="listbox"
        aria-expanded={expanded}
        aria-controls={expanded ? `${id}-listbox` : undefined}
        aria-activedescendant={expanded && active ? `${id}-option-${activeIndex}` : undefined}
        disabled={disabled || !hasOptions}
        className={`conch-select ${className}`}
        onPointerDown={(event) => {
          if (event.button !== 0) return;
          // WebKit may blur the focused button before click, closing then reopening it.
          pointerExpanded.current = expanded;
          event.preventDefault();
          event.currentTarget.focus();
        }}
        onPointerCancel={() => {
          pointerExpanded.current = null;
        }}
        onClick={(event) => {
          event.preventDefault();
          event.stopPropagation();
          const wasOpen = pointerExpanded.current ?? expanded;
          pointerExpanded.current = null;
          event.currentTarget.focus();
          wasOpen ? setOpen(false) : show();
        }}
        onKeyDown={onKeyDown}
        onBlur={(event) => {
          if (!menu.current?.contains(event.relatedTarget)) setOpen(false);
        }}
      >
        <span className="conch-select-value">{valueLabel ?? selected?.label ?? placeholderText}</span>
        <ChevronDown size={14} aria-hidden="true" className="conch-select-chevron" />
      </button>
      {expanded &&
        createPortal(
          <div
            ref={menu}
            {...(!searchLabel ? listbox : {})}
            className="conch-select-menu"
            style={position}
            onPointerDown={(event) => {
              if (event.target !== searchInput.current) event.preventDefault();
            }}
          >
            {searchLabel ? (
              <>
                <div className="sticky top-0 z-10 bg-panel p-1">
                  <input
                    ref={searchInput}
                    type="search"
                    className="w-full rounded border border-edge bg-raised px-2 py-1.5 text-xs"
                    aria-label={searchLabel}
                    placeholder={searchLabel}
                    value={query}
                    onChange={(event) => setQuery(event.target.value)}
                    aria-controls={`${id}-listbox`}
                    aria-activedescendant={active ? `${id}-option-${activeIndex}` : undefined}
                    onKeyDown={onKeyDown}
                    onBlur={(event) => {
                      if (event.relatedTarget !== trigger.current) setOpen(false);
                    }}
                  />
                </div>
                <div {...listbox}>{items}</div>
                {!visible.length && (
                  <p role="status" className="px-2 py-2 text-xs text-weak">
                    {emptyOptionsText}
                  </p>
                )}
              </>
            ) : (
              items
            )}
          </div>,
          trigger.current?.closest('[role="dialog"]') ?? document.body,
        )}
    </>
  );
}
