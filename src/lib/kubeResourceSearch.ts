import { useEffect, useMemo, useRef, useState } from "react";
import { ipc } from "./ipc";
import type { KubeResourceRow } from "./kube";

export interface KubeSearchMode {
  caseSensitive: boolean;
  regex: boolean;
}
export const defaultKubeSearch: KubeSearchMode = { caseSensitive: false, regex: false };
export const resourceSearchFields = (row: KubeResourceRow) => [
  row.name,
  row.namespace,
  ...row.columns,
  ...row.details.map(([, value]) => value),
  row.related?.name ?? "",
  ...(row.node
    ? [
        ...row.node.conditions.flatMap((c) => [c.type, c.status, c.reason, c.message]),
        ...row.node.addresses.flat(),
        ...row.node.taints.flat(),
        ...row.node.capacity.flat(),
      ]
    : []),
];
const noRows: never[] = [];

export function useKubeSearch<T>(
  items: T[] | undefined,
  query: string,
  mode: KubeSearchMode,
  fields: (row: T) => string[],
) {
  const { caseSensitive, regex } = mode;
  const pattern = regex ? query : query.trim();
  const oversized = regex && new TextEncoder().encode(pattern).length > 512;
  const [matched, setMatched] = useState<{
    items: T[];
    pattern: string;
    caseSensitive: boolean;
    indexes: number[];
    error: string;
  }>();
  const [debounced, setDebounced] = useState(pattern);
  useEffect(() => {
    if (!regex) return;
    const timer = window.setTimeout(() => setDebounced(pattern), 140);
    return () => window.clearTimeout(timer);
  }, [pattern, regex]);
  useEffect(() => {
    if (!regex || !pattern || oversized || debounced !== pattern || !items) return;
    let cancelled = false;
    void ipc.kubeFilterResources(pattern, caseSensitive, items.map(fields)).then(
      (indexes) => {
        if (!cancelled) setMatched({ items, pattern, caseSensitive, indexes, error: "" });
      },
      (reason) => {
        if (!cancelled) setMatched({ items, pattern, caseSensitive, indexes: [], error: String(reason) });
      },
    );
    return () => {
      cancelled = true;
    };
  }, [items, pattern, debounced, caseSensitive, regex, oversized, fields]);
  const fieldsRef = useRef(fields);
  fieldsRef.current = fields;
  const plainRows = useMemo(() => {
    if (oversized || !pattern || !items || regex) return noRows as T[];
    const needle = caseSensitive ? pattern : pattern.toLowerCase();
    return items.filter((row) =>
      fieldsRef
        .current(row)
        .some((field) => (caseSensitive ? field : field?.toLowerCase())?.includes(needle)),
    );
  }, [items, pattern, caseSensitive, regex, oversized]);
  if (oversized) return { rows: noRows, error: "正则表达式最多 512 字节。", busy: false };
  if (!pattern || !items) return { rows: items ?? noRows, error: "", busy: false };
  if (!regex) {
    return {
      rows: plainRows,
      error: "",
      busy: false,
    };
  }
  if (matched?.items !== items || matched.pattern !== pattern || matched.caseSensitive !== caseSensitive) {
    return { rows: noRows, error: "", busy: true };
  }
  return { rows: matched.indexes.map((index) => items[index]), error: matched.error, busy: false };
}
