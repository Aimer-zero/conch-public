import {
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
} from "react";
import { createPortal } from "react-dom";
import { Check, ChevronDown } from "lucide-react";

const COMBOBOX_OPEN_EVENT = "conch-combobox-open";

export interface ComboboxOption {
  value: string;
  label?: string;
  hint?: string;
}

interface Props {
  value: string;
  options: ComboboxOption[];
  onChange: (value: string) => void;
  onSelectOption?: (value: string) => void;
  "aria-label": string;
  toggleLabel?: string;
  placeholder?: string;
  disabled?: boolean;
  className?: string;
  inputClassName?: string;
}

export function Combobox({
  value,
  options,
  onChange,
  onSelectOption,
  "aria-label": label,
  toggleLabel,
  placeholder,
  disabled,
  className = "",
  inputClassName = "",
}: Props) {
  const id = useId();
  const wrapper = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState(false);
  const [showAll, setShowAll] = useState(false);
  const [activeIndex, setActiveIndex] = useState(0);
  const [position, setPosition] = useState<CSSProperties>({});

  const visible = useMemo(() => {
    const q = value.trim().toLocaleLowerCase();
    if (showAll || !q) return options;
    const exactPreset = options.some((o) => o.value.toLocaleLowerCase() === q);
    if (exactPreset) return options;
    const filtered = options.filter((o) => {
      const hay = `${o.value} ${o.label ?? ""} ${o.hint ?? ""}`.toLocaleLowerCase();
      return hay.includes(q);
    });
    return filtered;
  }, [options, value, showAll]);

  const expanded = open && !disabled && visible.length > 0;
  const clampedActive = visible.length > 0 ? Math.min(activeIndex, visible.length - 1) : -1;

  useEffect(() => {
    if (disabled) setOpen(false);
  }, [disabled]);

  useLayoutEffect(() => {
    if (!expanded || !wrapper.current) return;
    function place() {
      const host = wrapper.current;
      if (!host) return;
      const rect = host.getBoundingClientRect();
      const gap = 4;
      const margin = 8;
      const below = window.innerHeight - rect.bottom - gap - margin;
      const above = rect.top - gap - margin;
      const desired = Math.min(260, visible.length * 32 + 12);
      const upward = below < desired && above > below;
      const width = Math.min(Math.max(rect.width, 256), window.innerWidth - margin * 2);
      setPosition({
        width,
        left: Math.max(margin, Math.min(rect.left, window.innerWidth - width - margin)),
        ...(upward ? { bottom: window.innerHeight - rect.top + gap } : { top: rect.bottom + gap }),
        maxHeight: Math.max(80, Math.min(260, upward ? above : below)),
      });
    }
    function onScroll(event: Event) {
      if (!menuRef.current?.contains(event.target as Node)) place();
    }
    place();
    window.addEventListener("resize", place);
    window.addEventListener("scroll", onScroll, true);
    const observer = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(place);
    observer?.observe(wrapper.current);
    return () => {
      window.removeEventListener("resize", place);
      window.removeEventListener("scroll", onScroll, true);
      observer?.disconnect();
    };
  }, [expanded, visible.length]);

  useEffect(() => {
    if (expanded && clampedActive >= 0) {
      document.getElementById(`${id}-option-${clampedActive}`)?.scrollIntoView?.({ block: "nearest" });
    }
  }, [expanded, clampedActive, id]);

  useEffect(() => {
    if (!open) return;
    window.dispatchEvent(new CustomEvent<string>(COMBOBOX_OPEN_EVENT, { detail: id }));
    function onOtherOpen(ev: Event) {
      if ((ev as CustomEvent<string>).detail !== id) setOpen(false);
    }
    function outside(event: PointerEvent) {
      const target = event.target as Node;
      if (!wrapper.current?.contains(target) && !menuRef.current?.contains(target)) {
        setOpen(false);
      }
    }
    const close = () => setOpen(false);
    window.addEventListener(COMBOBOX_OPEN_EVENT, onOtherOpen);
    document.addEventListener("pointerdown", outside, true);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener(COMBOBOX_OPEN_EVENT, onOtherOpen);
      document.removeEventListener("pointerdown", outside, true);
      window.removeEventListener("blur", close);
    };
  }, [open, id]);

  function choose(option: ComboboxOption) {
    onChange(option.value);
    onSelectOption?.(option.value);
    setOpen(false);
    setShowAll(false);
    inputRef.current?.focus();
  }

  function onKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    if (event.key === "ArrowDown") {
      event.preventDefault();
      if (!open) {
        setShowAll(true);
        setOpen(true);
        setActiveIndex(0);
      } else if (visible.length > 0) {
        setActiveIndex((i) => (i + 1) % visible.length);
      }
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      if (!open) {
        setShowAll(true);
        setOpen(true);
        setActiveIndex(Math.max(0, visible.length - 1));
      } else if (visible.length > 0) {
        setActiveIndex((i) => (i - 1 + visible.length) % visible.length);
      }
    } else if (event.key === "Enter" && expanded && clampedActive >= 0) {
      event.preventDefault();
      choose(visible[clampedActive]);
    } else if (event.key === "Escape" && open) {
      event.preventDefault();
      event.stopPropagation();
      setOpen(false);
    } else if (event.key === "Tab") {
      setOpen(false);
    }
  }

  return (
    <div
      ref={wrapper}
      className={`relative flex min-w-0 items-center rounded-md border border-edge bg-panel transition-colors focus-within:border-neutral-400 ${disabled ? "opacity-50" : ""} ${className}`}
    >
      <input
        ref={inputRef}
        type="text"
        role="combobox"
        aria-label={label}
        aria-autocomplete="list"
        aria-expanded={expanded}
        aria-controls={expanded ? `${id}-listbox` : undefined}
        aria-activedescendant={expanded && clampedActive >= 0 ? `${id}-option-${clampedActive}` : undefined}
        value={value}
        disabled={disabled}
        placeholder={placeholder}
        spellCheck={false}
        onFocus={() => {
          setShowAll(false);
          setActiveIndex(0);
          setOpen(true);
        }}
        onBlur={(e) => {
          const next = e.relatedTarget as Node | null;
          if (!wrapper.current?.contains(next) && !menuRef.current?.contains(next)) {
            setOpen(false);
          }
        }}
        onChange={(e) => {
          onChange(e.target.value);
          setShowAll(false);
          setActiveIndex(0);
          setOpen(true);
        }}
        onKeyDown={onKeyDown}
        className={`min-w-0 flex-1 bg-transparent px-2 py-1 font-mono text-[11px] text-neutral-100 placeholder:text-neutral-500 focus:outline-none ${inputClassName}`}
      />
      <button
        type="button"
        tabIndex={-1}
        disabled={disabled || options.length === 0}
        aria-label={toggleLabel ?? label}
        onMouseDown={(e) => {
          // Keep focus from bouncing before click toggles the dropdown
          e.preventDefault();
        }}
        onClick={(e) => {
          e.preventDefault();
          e.stopPropagation();
          if (open) {
            setOpen(false);
          } else {
            setShowAll(true);
            const matchedIdx = options.findIndex(
              (o) => o.value.toLocaleLowerCase() === value.trim().toLocaleLowerCase(),
            );
            setActiveIndex(matchedIdx >= 0 ? matchedIdx : 0);
            setOpen(true);
            inputRef.current?.focus();
          }
        }}
        className="flex h-full shrink-0 items-center justify-center px-1.5 text-weak transition-colors hover:text-neutral-200 disabled:opacity-40"
      >
        <ChevronDown
          size={12}
          aria-hidden="true"
          className={`transition-transform ${expanded ? "rotate-180 text-neutral-200" : ""}`}
        />
      </button>

      {expanded &&
        createPortal(
          <div
            ref={menuRef}
            id={`${id}-listbox`}
            role="listbox"
            aria-label={label}
            className="conch-select-menu"
            style={position}
            onPointerDown={(event) => {
              event.preventDefault();
            }}
          >
            {visible.map((option, index) => {
              const selected = option.value.toLocaleLowerCase() === value.trim().toLocaleLowerCase();
              return (
                <div
                  key={option.value}
                  id={`${id}-option-${index}`}
                  role="option"
                  aria-selected={selected}
                  data-active={index === clampedActive}
                  className="conch-select-option font-mono text-[11px]"
                  onPointerMove={() => setActiveIndex(index)}
                  onClick={(event) => {
                    event.preventDefault();
                    event.stopPropagation();
                    choose(option);
                  }}
                >
                  <span className="flex min-w-0 flex-1 items-baseline justify-between gap-2">
                    <span className="truncate">{option.label ?? option.value}</span>
                    {option.hint && (
                      <span className="shrink-0 font-sans text-[10px] text-weak">{option.hint}</span>
                    )}
                  </span>
                  <Check
                    size={13}
                    aria-hidden="true"
                    className={selected ? "shrink-0" : "invisible shrink-0"}
                  />
                </div>
              );
            })}
          </div>,
          wrapper.current?.closest('[role="dialog"]') ?? document.body,
        )}
    </div>
  );
}
