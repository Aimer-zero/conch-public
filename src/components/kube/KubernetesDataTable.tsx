import { isValidElement, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  ArrowDown,
  ArrowLeft,
  ArrowRight,
  ArrowUp,
  Columns3,
  Download,
  FileJson,
  GripVertical,
} from "lucide-react";
import { ipc } from "../../lib/ipc";

export function KubeResourceName({ name }: { name: string }) {
  // 副本名通常只在末尾有区别，窄列优先省略中间部分。
  const suffix = name.match(/-[a-z0-9]{1,10}$/)?.[0];
  if (!suffix || name.length < 16) return <span className="truncate">{name}</span>;
  return (
    <>
      <span className="truncate">{name.slice(0, -suffix.length)}</span>
      <span className="shrink-0">{suffix}</span>
    </>
  );
}

interface KubeColumn<T> {
  label: string;
  extra?: boolean;
  hideByDefault?: boolean;
  priority?: "wide";
  numeric?: boolean;
  minWidth?: number;
  render?: (row: T) => ReactNode;
  className?: string;
  sortValue?: (row: T) => number | undefined;
}

const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });
const rowPageSize = 150;
type Layout = { shown?: string[]; hidden: string[]; widths: Record<string, number>; order: string[] };
const cleanLayout: Layout = { hidden: [], widths: {}, order: [] };

function readLayout(label: string): Layout {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(`conch.kube.columns.${label}`) ?? "null");
    if (
      !saved ||
      typeof saved !== "object" ||
      !("hidden" in saved) ||
      !("widths" in saved) ||
      !Array.isArray(saved.hidden) ||
      !saved.widths ||
      typeof saved.widths !== "object"
    )
      return cleanLayout;
    return {
      shown:
        "shown" in saved && Array.isArray(saved.shown)
          ? saved.shown.filter((key): key is string => typeof key === "string").slice(0, 32)
          : [],
      hidden: saved.hidden.filter((key): key is string => typeof key === "string").slice(0, 32),
      order:
        "order" in saved && Array.isArray(saved.order)
          ? saved.order.filter((key): key is string => typeof key === "string").slice(0, 32)
          : [],
      widths: Object.fromEntries(
        Object.entries(saved.widths).filter(
          ([, value]) => typeof value === "number" && value >= 48 && value <= 720,
        ),
      ),
    };
  } catch {
    return cleanLayout;
  }
}
function cellText(value: ReactNode): string {
  if (typeof value === "string" || typeof value === "number") return String(value);
  if (Array.isArray(value)) return value.map(cellText).join(" ");
  return isValidElement<{ children?: ReactNode }>(value) ? cellText(value.props.children) : "";
}

function encodeKubeCsv(rows: string[][]) {
  const field = (value: string) => {
    const spreadsheetFormula = /^[\t\r\n]|^\s*[=+@-]/.test(value);
    return `"${(spreadsheetFormula ? "'" + value : value).replace(/"/g, '""')}"`;
  };
  return "\uFEFF" + rows.map((row) => row.map(field).join(",")).join("\r\n") + "\r\n";
}

function compareSortValues(
  a: string | number | undefined,
  b: string | number | undefined,
  direction: 1 | -1,
) {
  if (typeof a === "string" && typeof b === "string") return direction * collator.compare(a, b);
  const first = typeof a === "number" && Number.isFinite(a) ? a : undefined;
  const second = typeof b === "number" && Number.isFinite(b) ? b : undefined;
  if (first === undefined) return second === undefined ? 0 : 1;
  if (second === undefined) return -1;
  return direction * (first - second);
}

export function KubernetesDataTable<T extends { name: string; uid: string }>({
  label,
  items,
  columns,
  selected,
  values,
  rowLabel,
  nameDescription,
  displayName,
  disabled,
  onSelect,
  action,
  wideActions,
  empty,
  checked,
  onCheck,
  canCheck,
  checkLabel,
  onCheckPage,
  toolbar,
  exportName,
}: {
  label: string;
  items: T[];
  columns: KubeColumn<T>[];
  selected: string;
  values: (row: T) => ReactNode[];
  rowLabel: (row: T) => string;
  toolbar?: ReactNode;
  exportName?: string;
  wideActions?: boolean;
  displayName?: (row: T) => ReactNode;
  nameDescription?: (row: T) => ReactNode;
  checked?: string[];
  onCheck?: (uid: string) => void;
  canCheck?: (row: T) => boolean;
  checkLabel?: (row: T) => string;
  onCheckPage?: (uids: string[], select: boolean) => void;
  disabled?: boolean;
  onSelect: (row: T) => void;
  action?: (row: T) => ReactNode;
  empty: string;
}) {
  const [exportStatus, setExportStatus] = useState<"idle" | "saving" | "saved">("idle");
  const [exportError, setExportError] = useState("");
  const [sort, setSort] = useState<{ column: string; direction: 1 | -1 }>();
  const [page, setPage] = useState(0);
  const [layout, setLayout] = useState<Layout>(() => (exportName ? readLayout(exportName) : cleanLayout));
  const { widths, hidden, order } = layout;
  const orderLabels = useMemo(
    () => [...new Set([...order, ...columns.map((column) => column.label)])],
    [order, columns],
  );
  const ordered = useMemo(
    () =>
      columns
        .map((column, index) => ({ column, index }))
        .sort((a, b) => orderLabels.indexOf(a.column.label) - orderLabels.indexOf(b.column.label)),
    [columns, orderLabels],
  );
  const visibleColumns = useMemo(
    () => ordered.filter(({ column }) => !hidden.includes(column.label)),
    [ordered, hidden],
  );
  // 无采样或单一命名空间时只精简默认视图。导出仍尊重原有列设置，手选列始终优先。
  function isDisplayed(column: KubeColumn<T>) {
    return (
      !hidden.includes(column.label) &&
      (!column.hideByDefault ||
        layout.shown?.includes(column.label) ||
        order.includes(column.label) ||
        widths[column.label] != null)
    );
  }
  const displayedColumns = visibleColumns.filter(({ column }) => isDisplayed(column));
  const columnControl =
    !!layout.shown?.length || hidden.length > 0 || order.length > 0 || Object.keys(widths).length > 0;
  // 保留已保存的布局，旧版本偏窄的指标列在渲染时按最小可读宽度修正。
  function columnWidth(column: KubeColumn<T>) {
    const saved = widths[column.label];
    return column.minWidth ? Math.max(saved ?? 0, column.minWidth) : saved;
  }
  // 用户恢复隐藏列时允许横向滚动，避免手动列宽挤掉状态和名称。
  const customPodWidth =
    exportName === "pods.csv" && columnControl
      ? (widths["名称"] ?? 224) +
        (onCheck ? 39 : 0) +
        (action ? (wideActions ? 112 : 39) : 0) +
        displayedColumns.reduce(
          (sum, { column }) => sum + (columnWidth(column) ?? (column.numeric ? 76 : 112)),
          0,
        )
      : undefined;
  const draggedColumn = useRef("");
  const [dropColumn, setDropColumn] = useState("");
  const [announcement, setAnnouncement] = useState("");
  function reorderColumn(from: string, to: string) {
    const source = orderLabels.indexOf(from);
    const target = orderLabels.indexOf(to);
    if (source < 0 || target < 0 || source === target) return;
    const next = [...orderLabels];
    next.splice(source, 1);
    next.splice(target, 0, from);
    saveLayout({ ...layout, order: next });
    setAnnouncement(`已移动${from}列`);
  }
  function saveLayout(next: Layout) {
    setLayout(next);
    if (!exportName) return;
    try {
      localStorage.setItem(`conch.kube.columns.${exportName}`, JSON.stringify(next));
    } catch {
      /* The layout still works in the current view. */
    }
  }
  const drag = useRef<{ x: number; width: number } | null>(null);
  const width = (column: string, px: number) =>
    saveLayout({ ...layout, widths: { ...widths, [column]: Math.max(48, Math.min(720, px)) } });
  const sortIndex = columns.findIndex((column) => column.label === sort?.column);
  const sortValue = columns[sortIndex]?.sortValue;
  const sortValueRef = useRef(sortValue);
  sortValueRef.current = sortValue;
  const valuesRef = useRef(values);
  valuesRef.current = values;
  const rows = useMemo(
    () =>
      sort && (sort.column === "名称" || sortIndex >= 0)
        ? items
            .map((row) => ({
              row,
              value: sortValueRef.current
                ? sortValueRef.current(row)
                : sortIndex < 0
                  ? row.name
                  : cellText(valuesRef.current(row)[sortIndex]),
            }))
            .sort((a, b) => compareSortValues(a.value, b.value, sort.direction))
            .map(({ row }) => row)
        : items,
    [items, sort, sortIndex],
  );
  const checkedSet = useMemo(() => new Set(checked ?? []), [checked]);
  const [exportKind, setExportKind] = useState<"csv" | "json">("csv");
  async function exportRows() {
    if (!exportName || exportStatus === "saving") return;
    setExportKind("csv");
    setExportStatus("saving");
    setExportError("");
    try {
      const header = ["名称", ...visibleColumns.map(({ column }) => column.label)];
      const data = rows.map((row) => {
        const cells = values(row);
        return [row.name, ...visibleColumns.map(({ index }) => cellText(cells[index]))];
      });
      const saved = await ipc.kubeExportCsv(exportName, encodeKubeCsv([header, ...data]));
      setExportStatus(saved ? "saved" : "idle");
    } catch (reason) {
      setExportStatus("idle");
      setExportError(String(reason));
    }
  }
  const [virtualScroll, setVirtualScroll] = useState(true);
  const [scrollTop, setScrollTop] = useState(0);
  const scrollRafRef = useRef<number | null>(null);
  const lastTopRowRef = useRef(0);
  const virtualContainerRef = useRef<HTMLDivElement>(null);
  const [virtualViewportHeight, setVirtualViewportHeight] = useState(540);
  const virtualRowHeight = 34;
  const virtualOverscan = 8;

  useEffect(() => {
    return () => {
      if (scrollRafRef.current !== null) cancelAnimationFrame(scrollRafRef.current);
    };
  }, []);

  const hasRows = rows.length > 0;
  useEffect(() => {
    const el = virtualContainerRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver((entries) => {
      const h = entries[0]?.contentRect?.height;
      if (h && h >= 200) setVirtualViewportHeight(Math.round(h));
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, [hasRows, virtualScroll]);

  async function exportRowsJson() {
    if (!exportName) return;
    setExportKind("json");
    const jsonName = exportName.replace(/\.csv$/i, ".json");
    const payload = rows.map((row) => {
      const cells = values(row);
      const record: Record<string, string> = { name: row.name, uid: row.uid };
      for (const { column, index } of visibleColumns) {
        record[column.label] = cellText(cells[index]);
      }
      return record;
    });
    const text = JSON.stringify(payload, null, 2);
    try {
      const saved = await ipc.exportTextFile?.(jsonName, text);
      if (saved) {
        setExportStatus("saved");
        return;
      }
    } catch {
      // Fallback to browser download / clipboard
    }
    try {
      const blob = new Blob([text], { type: "application/json;charset=utf-8" });
      const url = URL.createObjectURL(blob);
      const link = document.createElement("a");
      link.href = url;
      link.download = jsonName;
      document.body.appendChild(link);
      link.click();
      link.remove();
      URL.revokeObjectURL(url);
      setExportStatus("saved");
    } catch {
      await navigator.clipboard?.writeText(text);
      setExportStatus("saved");
    }
  }

  const lastPage = Math.max(0, Math.ceil(rows.length / rowPageSize) - 1);
  const shownPage = Math.min(page, lastPage);
  const offset = shownPage * rowPageSize;
  const useVirtualWindow = virtualScroll && rows.length > 40;
  const virtualStart = useVirtualWindow
    ? Math.max(0, Math.floor(scrollTop / virtualRowHeight) - virtualOverscan)
    : 0;
  const virtualVisibleCount = Math.ceil(virtualViewportHeight / virtualRowHeight) + virtualOverscan * 2;
  const virtualEnd = useVirtualWindow ? Math.min(rows.length, virtualStart + virtualVisibleCount) : 0;
  const pageRows = useVirtualWindow
    ? rows.slice(virtualStart, virtualEnd)
    : rows.slice(offset, offset + rowPageSize);
  const topSpacerHeight = useVirtualWindow ? virtualStart * virtualRowHeight : 0;
  const bottomSpacerHeight = useVirtualWindow
    ? Math.max(0, (rows.length - virtualEnd) * virtualRowHeight)
    : 0;
  const eligible = onCheckPage
    ? pageRows.filter((row) => !canCheck || canCheck(row)).map((row) => row.uid)
    : [];
  const pageChecked = eligible.filter((uid) => checkedSet.has(uid)).length;
  const allChecked = eligible.length > 0 && pageChecked === eligible.length;
  const revealed = useRef("");
  useEffect(() => {
    if (selected === revealed.current) return;
    if (!selected) {
      revealed.current = "";
      return;
    }
    const index = rows.findIndex((row) => row.uid === selected);
    if (index < 0) return;
    revealed.current = selected;
    setPage(Math.floor(index / rowPageSize));
    if (useVirtualWindow && virtualContainerRef.current) {
      const targetTop = Math.max(0, index * virtualRowHeight - Math.floor(virtualViewportHeight / 3));
      virtualContainerRef.current.scrollTop = targetTop;
      setScrollTop(targetTop);
    }
  }, [rows, selected, useVirtualWindow, virtualViewportHeight]);
  const cellClass = (column: KubeColumn<T>) =>
    [
      column.extra && "kube-column-extra",
      column.priority && "kube-column-wide",
      column.numeric && "kube-column-number",
      column.className,
    ]
      .filter(Boolean)
      .join(" ");
  function heading(column: KubeColumn<T>) {
    const name = column.label;
    const direction = sort?.column === name ? sort.direction : 0;
    const movable = !!exportName && name !== "名称";
    return (
      <th
        key={name}
        scope="col"
        className={`${cellClass(column)} ${name === "名称" ? "kube-column-name" : ""} ${dropColumn === name ? "ring-1 ring-inset ring-accent" : ""}`}
        style={{ width: columnWidth(column) }}
        aria-sort={direction === 1 ? "ascending" : direction === -1 ? "descending" : undefined}
        onDragOver={
          movable
            ? (event) => {
                if (draggedColumn.current && draggedColumn.current !== name) {
                  event.preventDefault();
                  event.dataTransfer.dropEffect = "move";
                  setDropColumn(name);
                }
              }
            : undefined
        }
        onDragLeave={
          movable
            ? (event) => {
                if (
                  !(event.relatedTarget instanceof Node) ||
                  !event.currentTarget.contains(event.relatedTarget)
                )
                  setDropColumn("");
              }
            : undefined
        }
        onDrop={
          movable
            ? (event) => {
                if (!draggedColumn.current) return;
                event.preventDefault();
                reorderColumn(draggedColumn.current, name);
                setDropColumn("");
                draggedColumn.current = "";
              }
            : undefined
        }
      >
        {movable && (
          <span
            className="kube-column-grip mr-0.5 inline-flex cursor-grab align-middle text-weak hover:text-accent"
            draggable
            title={`拖动${name}列`}
            onDragStart={(event) => {
              draggedColumn.current = name;
              event.dataTransfer.effectAllowed = "move";
              event.dataTransfer.setData("text/plain", name);
            }}
            onDragEnd={() => {
              draggedColumn.current = "";
              setDropColumn("");
            }}
          >
            <GripVertical size={12} aria-hidden="true" />
          </span>
        )}
        <button
          className="kube-sort-heading"
          type="button"
          title={name}
          style={movable ? { maxWidth: "calc(100% - 14px)" } : undefined}
          onClick={() => {
            setPage(0);
            setSort({ column: name, direction: direction === 1 ? -1 : 1 });
          }}
        >
          <span className="truncate">{name}</span>
          {direction === 1 ? <ArrowUp size={12} /> : direction === -1 ? <ArrowDown size={12} /> : null}
        </button>
        <span
          className="kube-resize-column"
          role="separator"
          aria-label={`调整${name}列宽`}
          aria-orientation="vertical"
          aria-valuemin={column.minWidth ?? 48}
          aria-valuemax={720}
          aria-valuenow={columnWidth(column)}
          tabIndex={0}
          onPointerDown={(event) => {
            drag.current = { x: event.clientX, width: event.currentTarget.parentElement!.offsetWidth };
            event.currentTarget.setPointerCapture(event.pointerId);
          }}
          onPointerMove={(event) => {
            if (drag.current && event.currentTarget.hasPointerCapture(event.pointerId))
              width(name, drag.current.width + event.clientX - drag.current.x);
          }}
          onLostPointerCapture={() => {
            drag.current = null;
          }}
          onKeyDown={(event) => {
            if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
            event.preventDefault();
            width(
              name,
              event.currentTarget.parentElement!.offsetWidth + (event.key === "ArrowRight" ? 12 : -12),
            );
          }}
        />
      </th>
    );
  }
  return (
    <section className="kube-data-region min-w-0" aria-label={label}>
      {(toolbar || exportName || rows.length > rowPageSize) && (
        <div className="sticky left-0 flex flex-wrap items-center gap-x-3 border-b border-edge px-3 text-xs">
          {toolbar}
          {exportName && !!columns.length && (
            <details>
              <summary className="flex w-fit cursor-pointer list-none items-center gap-1.5 py-1.5 text-weak hover:text-text">
                <Columns3 size={14} aria-hidden="true" />
                表格列
              </summary>
              <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5 pb-2">
                {ordered.map(({ column }, index) => (
                  <div key={column.label} className="flex items-center gap-1">
                    <label className="flex items-center gap-1.5">
                      <input
                        type="checkbox"
                        checked={!!isDisplayed(column)}
                        onChange={(event) => {
                          const next = event.target.checked
                            ? hidden.filter((key) => key !== column.label)
                            : [...hidden, column.label];
                          if (sort?.column === column.label && !event.target.checked) setSort(undefined);
                          const shown = (layout.shown ?? []).filter((key) => key !== column.label);
                          if (event.target.checked) shown.push(column.label);
                          saveLayout({ ...layout, hidden: next, shown });
                        }}
                      />
                      {column.label}
                    </label>
                    <button
                      type="button"
                      className="toolbar-button"
                      aria-label={`左移${column.label}列`}
                      disabled={index === 0}
                      onClick={() => reorderColumn(column.label, ordered[index - 1].column.label)}
                    >
                      <ArrowLeft size={12} aria-hidden="true" />
                    </button>
                    <button
                      type="button"
                      className="toolbar-button"
                      aria-label={`右移${column.label}列`}
                      disabled={index === ordered.length - 1}
                      onClick={() => reorderColumn(column.label, ordered[index + 1].column.label)}
                    >
                      <ArrowRight size={12} aria-hidden="true" />
                    </button>
                  </div>
                ))}
                <button
                  className="toolbar-button"
                  type="button"
                  disabled={!columnControl}
                  onClick={() => {
                    saveLayout(cleanLayout);
                    setAnnouncement("已恢复默认列顺序");
                  }}
                >
                  恢复默认列
                </button>
              </div>
            </details>
          )}
          {exportName && (
            <>
              <button
                type="button"
                className="toolbar-button"
                disabled={!items.length || exportStatus === "saving" || disabled}
                onClick={() => void exportRows()}
              >
                <Download size={14} aria-hidden="true" />
                导出 CSV
              </button>
              <button
                type="button"
                className="toolbar-button"
                disabled={!items.length || disabled}
                onClick={() => void exportRowsJson()}
              >
                <FileJson size={14} aria-hidden="true" />
                导出 JSON
              </button>
            </>
          )}
          {rows.length > rowPageSize && (
            <button
              type="button"
              className={`toolbar-button ${virtualScroll ? "border-accent text-accent" : ""}`}
              aria-pressed={virtualScroll}
              onClick={() => {
                setVirtualScroll((v) => !v);
                setScrollTop(0);
              }}
            >
              {virtualScroll ? `虚拟滚动 (${rows.length})` : "切换虚拟滚动"}
            </button>
          )}
          {exportStatus === "saved" && (
            <span role="status" className="self-center text-ok">
              {exportKind === "json" ? "已导出 JSON" : "已导出 CSV"}
            </span>
          )}
          <span className="sr-only" role="status">
            {announcement}
          </span>
          {exportError && (
            <p role="alert" className="w-full text-danger">
              {exportError}
            </p>
          )}
        </div>
      )}
      {items.length ? (
        <>
          {lastPage > 0 && !useVirtualWindow && (
            <nav
              aria-label={`${label}分页`}
              className="flex flex-wrap items-center justify-end gap-2 border-b border-edge px-3 py-1 text-xs"
            >
              <span className="mr-auto tabular-nums text-weak">
                显示 {offset + 1}–{Math.min(offset + rowPageSize, rows.length)} / {rows.length}
              </span>
              <button
                type="button"
                className="toolbar-button"
                disabled={!shownPage}
                onClick={() => setPage(shownPage - 1)}
              >
                上一页
              </button>
              <button
                type="button"
                className="toolbar-button"
                disabled={shownPage === lastPage}
                onClick={() => setPage(shownPage + 1)}
              >
                下一页
              </button>
            </nav>
          )}
          <div
            ref={virtualContainerRef}
            className={useVirtualWindow ? "overflow-auto" : undefined}
            style={useVirtualWindow ? { maxHeight: "min(68vh, 640px)" } : undefined}
            onScroll={
              useVirtualWindow
                ? (e) => {
                    const nextTop = e.currentTarget.scrollTop;
                    const nextRow = Math.floor(nextTop / virtualRowHeight);
                    if (nextRow === lastTopRowRef.current) return;
                    lastTopRowRef.current = nextRow;
                    if (scrollRafRef.current !== null) cancelAnimationFrame(scrollRafRef.current);
                    scrollRafRef.current = requestAnimationFrame(() => {
                      scrollRafRef.current = null;
                      setScrollTop(nextTop);
                    });
                  }
                : undefined
            }
          >
            <table
              className="kube-data-table"
              style={customPodWidth ? { minWidth: customPodWidth } : undefined}
              data-pods={exportName === "pods.csv" || undefined}
              data-custom-columns={columnControl || undefined}
              aria-label={label}
            >
              <thead>
                <tr>
                  {onCheck && (
                    <th scope="col" className="kube-column-action">
                      {onCheckPage ? (
                        <input
                          type="checkbox"
                          aria-label="选择本页可操作项"
                          checked={allChecked}
                          ref={(node) => {
                            if (node) node.indeterminate = pageChecked > 0 && !allChecked;
                          }}
                          disabled={disabled || !eligible.length}
                          onChange={() => onCheckPage(eligible, !allChecked)}
                        />
                      ) : (
                        <span className="sr-only">批量选择</span>
                      )}
                    </th>
                  )}
                  {heading({ label: "名称" })}
                  {displayedColumns.map(({ column }) => heading(column))}
                  {action && (
                    <th
                      scope="col"
                      className="kube-column-action"
                      style={wideActions ? { width: 112 } : undefined}
                    >
                      <span className="sr-only">操作</span>
                    </th>
                  )}
                </tr>
              </thead>
              <tbody>
                {topSpacerHeight > 0 && (
                  <tr aria-hidden="true" style={{ height: topSpacerHeight }}>
                    <td colSpan={displayedColumns.length + (onCheck ? 2 : 1) + (action ? 1 : 0)} />
                  </tr>
                )}
                {pageRows.map((row) => {
                  const cells = values(row);
                  return (
                    <tr
                      key={row.uid}
                      data-selected={selected === row.uid}
                      onClick={(event) => {
                        if (disabled || (event.target as HTMLElement).closest("button, a, input")) return;
                        event.currentTarget.querySelector("button")?.focus({ preventScroll: true });
                        onSelect(row);
                      }}
                    >
                      {onCheck && (
                        <td className="kube-column-action">
                          <input
                            type="checkbox"
                            aria-label={checkLabel?.(row) ?? `选择 ${row.name}`}
                            checked={checkedSet.has(row.uid)}
                            onChange={() => onCheck(row.uid)}
                            disabled={disabled || (canCheck && !canCheck(row))}
                          />
                        </td>
                      )}
                      <th scope="row">
                        <button
                          type="button"
                          disabled={disabled}
                          className={displayName ? "kube-row-name flex" : "kube-row-name"}
                          title={row.name}
                          aria-label={rowLabel(row)}
                          aria-pressed={selected === row.uid}
                          onClick={(event) => {
                            event.currentTarget.focus({ preventScroll: true });
                            onSelect(row);
                          }}
                        >
                          {displayName ? displayName(row) : row.name}
                        </button>
                        {nameDescription && (
                          <div className="truncate text-[11px] font-normal text-weak">
                            {nameDescription(row)}
                          </div>
                        )}
                      </th>
                      {displayedColumns.map(({ column, index }) => (
                        <td
                          key={column.label}
                          className={cellClass(column)}
                          title={typeof cells[index] === "string" ? String(cells[index]) : undefined}
                        >
                          {column.render?.(row) ?? cells[index] ?? "—"}
                        </td>
                      ))}
                      {action && <td className="kube-column-action">{action(row)}</td>}
                    </tr>
                  );
                })}
                {bottomSpacerHeight > 0 && (
                  <tr aria-hidden="true" style={{ height: bottomSpacerHeight }}>
                    <td colSpan={displayedColumns.length + (onCheck ? 2 : 1) + (action ? 1 : 0)} />
                  </tr>
                )}
              </tbody>
            </table>
          </div>
        </>
      ) : (
        <p role="status" className="px-4 py-6 text-xs text-weak">
          {empty}
        </p>
      )}
    </section>
  );
}
