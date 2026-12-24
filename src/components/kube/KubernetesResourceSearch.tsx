import { useRef, useState } from "react";
import { CaseSensitive, History, Regex, Search, Star, X } from "lucide-react";
import type { KubeSearchMode } from "../../lib/kubeResourceSearch";

type SearchEntry = KubeSearchMode & { text: string };
type Saved = { recent: SearchEntry[]; favorites: SearchEntry[] };
const key = "conch.kube.searches.v1";
const maxEntries = 12;
const id = ({ text, caseSensitive, regex }: SearchEntry) => JSON.stringify([text, caseSensitive, regex]);

function readSearches(): Saved {
  const list = (value: unknown): SearchEntry[] =>
    Array.isArray(value)
      ? value
          .filter(
            (item) =>
              typeof item?.text === "string" &&
              item.text.length > 0 &&
              item.text.length <= 512 &&
              typeof item.caseSensitive === "boolean" &&
              typeof item.regex === "boolean",
          )
          .slice(0, maxEntries)
      : [];
  try {
    const saved = JSON.parse(localStorage.getItem(key) ?? "null");
    return { recent: list(saved?.recent), favorites: list(saved?.favorites) };
  } catch {
    return { recent: [], favorites: [] };
  }
}

export function KubernetesResourceSearch({
  query,
  mode,
  label,
  placeholder,
  onSearch,
}: {
  query: string;
  mode: KubeSearchMode;
  label: string;
  placeholder: string;
  onSearch: (text: string, mode: KubeSearchMode) => void;
}) {
  const [saved, setSaved] = useState(readSearches);
  const input = useRef<HTMLInputElement>(null);
  const history = useRef<HTMLDetailsElement>(null);
  const current = { ...mode, text: mode.regex ? query : query.trim() };
  const currentId = id(current);
  const starred = saved.favorites.some((item) => id(item) === currentId);
  function update(change: (previous: Saved) => Saved) {
    const next = change(readSearches());
    try {
      localStorage.setItem(key, JSON.stringify(next));
    } catch {
      /* Retain this view's search list. */
    }
    setSaved(next);
  }
  function remember(entry: SearchEntry) {
    if (!entry.text.trim()) return;
    update((data) => ({
      ...data,
      recent: [entry, ...data.recent.filter((item) => id(item) !== id(entry))].slice(0, maxEntries),
    }));
  }
  function star() {
    update((data) => ({
      ...data,
      favorites: data.favorites.some((item) => id(item) === currentId)
        ? data.favorites.filter((item) => id(item) !== currentId)
        : [current, ...data.favorites].slice(0, maxEntries),
    }));
  }
  return (
    <div
      className="kube-search-control flex flex-1 basis-64 min-w-[min(100%,16rem)] items-center rounded border border-edge bg-raised px-1 max-sm:order-last max-sm:basis-full sm:max-w-[26rem]"
      onBlur={(event) => {
        if (event.currentTarget.contains(event.relatedTarget)) return;
        if (history.current) history.current.open = false;
        remember(current);
      }}
    >
      <Search size={13} className="mx-1 shrink-0 text-weak" aria-hidden="true" />
      <input
        ref={input}
        type="search"
        aria-label={label}
        placeholder={placeholder}
        spellCheck={false}
        maxLength={512}
        value={query}
        onChange={(event) => onSearch(event.target.value, mode)}
        onFocus={() => setSaved(readSearches())}
        onKeyDown={(event) => {
          if (event.key === "Enter" && !event.nativeEvent.isComposing) remember(current);
        }}
        className="min-w-0 flex-1 bg-transparent py-1.5 text-xs"
      />
      {query && (
        <button
          type="button"
          className="toolbar-button"
          aria-label="清空搜索"
          title="清空搜索"
          onClick={() => {
            onSearch("", mode);
            input.current?.focus();
          }}
        >
          <X size={13} aria-hidden="true" />
        </button>
      )}
      <button
        type="button"
        className={`toolbar-button ${mode.caseSensitive ? "bg-accent/15 text-accent" : ""}`}
        aria-label="区分大小写"
        title="区分大小写"
        aria-pressed={mode.caseSensitive}
        onClick={() => onSearch(query, { ...mode, caseSensitive: !mode.caseSensitive })}
      >
        <CaseSensitive size={15} aria-hidden="true" />
      </button>
      <button
        type="button"
        className={`toolbar-button ${mode.regex ? "bg-accent/15 text-accent" : ""}`}
        aria-label="使用正则表达式"
        title="使用正则表达式"
        aria-pressed={mode.regex}
        onClick={() => onSearch(query, { ...mode, regex: !mode.regex })}
      >
        <Regex size={14} aria-hidden="true" />
      </button>
      <button
        type="button"
        className={`toolbar-button ${starred ? "text-accent" : ""}`}
        aria-label={starred ? "取消收藏搜索" : "收藏搜索"}
        title={starred ? "取消收藏搜索" : "收藏搜索"}
        aria-pressed={starred}
        disabled={!current.text.trim()}
        onClick={star}
      >
        <Star size={14} aria-hidden="true" />
      </button>
      <details
        ref={history}
        className="relative"
        onToggle={(event) => {
          if (event.currentTarget.open) setSaved(readSearches());
        }}
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            event.currentTarget.open = false;
            input.current?.focus();
          }
        }}
      >
        <summary
          className="toolbar-button list-none cursor-pointer"
          aria-label="搜索历史和收藏"
          title="搜索历史和收藏"
        >
          <History size={14} aria-hidden="true" />
        </summary>
        <div className="absolute right-0 z-30 max-h-72 w-64 overflow-auto rounded border border-edge bg-sidebar p-1 text-xs shadow-xl">
          {(["favorites", "recent"] as const).map((group) => {
            const entries =
              group === "favorites"
                ? saved.favorites
                : saved.recent.filter(
                    (item) => !saved.favorites.some((favorite) => id(favorite) === id(item)),
                  );
            return (
              <div key={group}>
                <p className="px-2 py-1 text-weak">{group === "favorites" ? "收藏" : "最近搜索"}</p>
                {!entries.length && <p className="px-2 py-1 text-weak">暂无记录</p>}
                {entries.map((entry) => (
                  <div key={id(entry)} className="flex items-center gap-1">
                    <button
                      type="button"
                      className="toolbar-button min-w-0 flex-1 justify-start"
                      title={entry.text}
                      onClick={() => {
                        input.current?.focus();
                        if (history.current) history.current.open = false;
                        onSearch(entry.text, entry);
                        remember(entry);
                      }}
                    >
                      {entry.caseSensitive && <CaseSensitive size={13} aria-label="区分大小写" />}
                      {entry.regex && <Regex size={13} aria-label="正则表达式" />}
                      <span className="truncate">{entry.text}</span>
                    </button>
                    <button
                      type="button"
                      className="toolbar-button"
                      aria-label={`移除${group === "favorites" ? "收藏" : "历史"} ${entry.text}`}
                      onClick={() =>
                        update((data) => ({
                          ...data,
                          [group]: data[group].filter((item) => id(item) !== id(entry)),
                        }))
                      }
                    >
                      <X size={13} aria-hidden="true" />
                    </button>
                  </div>
                ))}
              </div>
            );
          })}
        </div>
      </details>
    </div>
  );
}

export function KubernetesSearchStatus({ busy, error }: { busy: boolean; error: string }) {
  if (error)
    return (
      <p className="px-4 py-1.5 text-xs text-danger whitespace-pre-wrap" role="alert">
        {error}
      </p>
    );
  return busy ? (
    <p className="px-4 py-1.5 text-xs text-weak" role="status">
      正在匹配正则表达式…
    </p>
  ) : null;
}
