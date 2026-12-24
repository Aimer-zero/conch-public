import { useMemo, useRef, useState } from "react";
import { RefreshCw, Search, Shield, X } from "lucide-react";
import { ipc, type RbacPermissionRow } from "../../lib/ipc";
import type { KubeScope } from "../../lib/kube";
import { useI18n } from "../../lib/i18n";
import { Select } from "../Select";

const SUBJECT_KINDS = [
  { value: "ServiceAccount", label: "ServiceAccount" },
  { value: "User", label: "User" },
  { value: "Group", label: "Group" },
];

const WRITE_VERBS = new Set(["create", "update", "patch", "delete", "deletecollection", "*"]);

export function KubeRbacInspector({
  scope,
  label,
  namespaces,
  onClose,
  embedded = false,
}: {
  scope: KubeScope;
  label: string;
  namespaces: string[];
  onClose?: () => void;
  embedded?: boolean;
}) {
  const { t } = useI18n();
  const [subjectKind, setSubjectKind] = useState("ServiceAccount");
  const [subjectName, setSubjectName] = useState("default");
  const [subjectNamespace, setSubjectNamespace] = useState(scope.namespace || "default");
  const [rows, setRows] = useState<RbacPermissionRow[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [query, setQuery] = useState("");
  const [filterMode, setFilterMode] = useState<"all" | "write" | "sensitive">("all");
  const requestSeqRef = useRef(0);

  const nsOptions = useMemo(() => {
    const unique = Array.from(new Set([scope.namespace, "default", ...namespaces].filter(Boolean))).sort();
    return unique.map((ns) => ({ value: ns, label: ns }));
  }, [scope.namespace, namespaces]);

  async function runInspect(event?: React.FormEvent) {
    event?.preventDefault();
    const trimmed = subjectName.trim();
    if (!trimmed) return;
    const seq = ++requestSeqRef.current;
    setLoading(true);
    setError("");
    try {
      const result = await ipc.kubeRbacEffective(
        scope,
        subjectKind,
        trimmed,
        subjectKind === "ServiceAccount" ? subjectNamespace || null : null,
      );
      if (seq === requestSeqRef.current) {
        setRows(Array.isArray(result) ? result : []);
      }
    } catch (reason) {
      if (seq === requestSeqRef.current) {
        setError(String(reason));
        setRows(null);
      }
    } finally {
      if (seq === requestSeqRef.current) setLoading(false);
    }
  }

  const filtered = useMemo(() => {
    if (!rows) return [];
    const q = query.trim().toLowerCase();
    return rows.filter((row) => {
      const apiGroup = row.apiGroup ?? row.api_group ?? "";
      const viaRole = row.viaRole ?? row.via_role ?? "";
      const viaBinding = row.viaBinding ?? row.via_binding ?? "";
      if (filterMode === "write" && !row.verbs.some((v) => WRITE_VERBS.has(v.toLowerCase()))) return false;
      if (
        filterMode === "sensitive" &&
        !row.verbs.includes("*") &&
        row.resource !== "*" &&
        !["secrets", "clusterroles", "clusterrolebindings", "roles", "rolebindings", "pods/exec"].includes(
          row.resource.toLowerCase(),
        )
      ) {
        return false;
      }
      if (
        q &&
        !`${row.scope} ${row.namespace} ${apiGroup} ${row.resource} ${row.verbs.join(" ")} ${viaRole} ${viaBinding}`
          .toLowerCase()
          .includes(q)
      ) {
        return false;
      }
      return true;
    });
  }, [rows, query, filterMode]);

  return (
    <section
      aria-label="RBAC 有效权限矩阵"
      className={embedded ? "@container space-y-3 text-xs" : "@container space-y-3 p-4 text-xs"}
    >
      {!embedded && (
        <div className="flex items-center justify-between gap-2 border-b border-edge pb-2">
          <div className="flex min-w-0 flex-1 items-center gap-2 font-medium">
            <Shield size={14} className="shrink-0 text-accent" aria-hidden="true" />
            <h3 className="shrink-0 text-sm">RBAC 有效权限矩阵</h3>
            <span className="truncate font-normal text-weak" title={label}>
              {label}
            </span>
          </div>
          {onClose && (
            <button
              type="button"
              className="toolbar-button shrink-0"
              aria-label="关闭 RBAC 权限矩阵"
              onClick={onClose}
            >
              <X size={14} aria-hidden="true" />
            </button>
          )}
        </div>
      )}

      <form
        onSubmit={(e) => void runInspect(e)}
        className="grid items-end gap-2.5 @min-[360px]:grid-cols-2 @min-[680px]:grid-cols-[1fr_1fr_1fr_auto]"
      >
        <label className="grid gap-1">
          <span className="text-weak">{t("kube.access.subjectKind")}</span>
          <Select
            aria-label={t("kube.access.subjectKind")}
            value={subjectKind}
            options={SUBJECT_KINDS}
            onValueChange={setSubjectKind}
          />
        </label>
        <label className="grid gap-1">
          <span className="text-weak">{t("kube.access.subjectName")}</span>
          <input
            aria-label={t("kube.access.subjectName")}
            value={subjectName}
            onChange={(e) => setSubjectName(e.currentTarget.value)}
            placeholder={
              subjectKind === "ServiceAccount"
                ? "例如 default"
                : subjectKind === "Group"
                  ? "system:authenticated"
                  : "用户名"
            }
            required
            className="min-w-0 rounded border border-edge bg-raised px-2 py-1.5 font-mono outline-none focus:border-accent"
          />
        </label>
        {subjectKind === "ServiceAccount" ? (
          <label className="grid gap-1">
            <span className="text-weak">所属命名空间</span>
            <Select
              aria-label="主体命名空间"
              searchLabel="搜索命名空间"
              value={subjectNamespace}
              options={nsOptions}
              onValueChange={setSubjectNamespace}
            />
          </label>
        ) : (
          <div className="hidden @min-[680px]:block" />
        )}
        <div className="flex items-end justify-end">
          <button
            type="submit"
            className="toolbar-button bg-accent/15 text-accent"
            disabled={loading || !subjectName.trim()}
          >
            <RefreshCw size={13} className={loading ? "animate-spin" : ""} aria-hidden="true" />
            {loading ? "分析中…" : "分析有效权限"}
          </button>
        </div>
      </form>

      {error && (
        <p role="alert" className="break-words text-danger">
          {error}
        </p>
      )}

      {rows !== null && (
        <>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-1 rounded border border-edge bg-bg p-0.5">
              {(
                [
                  { id: "all", label: `全部 (${rows.length})` },
                  { id: "write", label: "写操作" },
                  { id: "sensitive", label: "高危 / Secrets" },
                ] as const
              ).map((tab) => (
                <button
                  key={tab.id}
                  type="button"
                  aria-pressed={filterMode === tab.id}
                  onClick={() => setFilterMode(tab.id)}
                  className={`rounded px-2 py-0.5 text-[11px] transition ${
                    filterMode === tab.id
                      ? "bg-raised font-medium text-neutral-100"
                      : "text-weak hover:text-neutral-200"
                  }`}
                >
                  {tab.label}
                </button>
              ))}
            </div>
            <div className="relative">
              <Search
                size={12}
                className="pointer-events-none absolute left-2 top-1/2 -translate-y-1/2 text-weak"
                aria-hidden="true"
              />
              <input
                type="search"
                aria-label="筛选有效权限"
                value={query}
                onChange={(e) => setQuery(e.currentTarget.value)}
                placeholder="筛选资源 / Verb / Role..."
                className="h-7 w-52 rounded border border-edge bg-bg pl-6 pr-2 text-xs outline-none focus:border-accent"
              />
            </div>
          </div>

          {filtered.length === 0 ? (
            <p className="rounded border border-edge bg-bg p-4 text-center text-weak">
              {rows.length === 0 ? "未查询到该主体的有效 RBAC 授权记录。" : "当前筛选条件下无匹配权限项。"}
            </p>
          ) : (
            <div className="max-h-72 overflow-auto rounded border border-edge bg-bg">
              <table className="w-full border-collapse text-left text-[11px]" aria-label="有效权限矩阵表">
                <thead className="sticky top-0 border-b border-edge bg-sidebar text-weak">
                  <tr>
                    <th className="px-2.5 py-1.5 font-normal">Scope</th>
                    <th className="px-2 py-1.5 font-normal">Namespace</th>
                    <th className="px-2 py-1.5 font-normal">API Group</th>
                    <th className="px-2 py-1.5 font-normal">Resource</th>
                    <th className="px-2 py-1.5 font-normal">Verbs</th>
                    <th className="px-2 py-1.5 font-normal">Via Role</th>
                    <th className="px-2.5 py-1.5 font-normal">Via Binding</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-edge/60 font-mono">
                  {filtered.map((row, idx) => {
                    const apiGroup = row.apiGroup ?? row.api_group ?? "";
                    const viaRole = row.viaRole ?? row.via_role ?? "";
                    const viaBinding = row.viaBinding ?? row.via_binding ?? "";
                    return (
                      <tr
                        key={`${row.scope}/${row.namespace}/${apiGroup}/${row.resource}/${viaRole}/${idx}`}
                        className="hover:bg-raised/40"
                      >
                        <td className="px-2.5 py-1.5">
                          <span
                            className={`rounded px-1.5 py-0.5 text-[10px] ${row.scope.toLowerCase() === "cluster" ? "bg-warn/15 text-warn" : "bg-panel text-weak"}`}
                          >
                            {row.scope}
                          </span>
                        </td>
                        <td className="px-2 py-1.5 text-weak">{row.namespace || "*"}</td>
                        <td className="px-2 py-1.5 text-weak">{apiGroup || "core"}</td>
                        <td className="px-2 py-1.5 text-neutral-100">{row.resource}</td>
                        <td className="px-2 py-1.5">
                          <div className="flex flex-wrap gap-1">
                            {row.verbs.map((v) => (
                              <span
                                key={v}
                                className={`rounded px-1 py-0.5 text-[10px] ${
                                  v === "*" || v === "delete" || v === "deletecollection"
                                    ? "bg-danger/15 text-danger"
                                    : WRITE_VERBS.has(v.toLowerCase())
                                      ? "bg-warn/15 text-warn"
                                      : "bg-ok/10 text-ok"
                                }`}
                              >
                                {v}
                              </span>
                            ))}
                          </div>
                        </td>
                        <td className="px-2 py-1.5 text-accent">{viaRole}</td>
                        <td className="px-2.5 py-1.5 text-weak">{viaBinding}</td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
        </>
      )}
    </section>
  );
}
