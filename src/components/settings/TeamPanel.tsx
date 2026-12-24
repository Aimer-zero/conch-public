import { useEffect, useRef, useState } from "react";
import {
  Copy,
  Download,
  ExternalLink,
  FolderKanban,
  History,
  KeyRound,
  Layers,
  Link2,
  Pencil,
  Plus,
  RefreshCw,
  Shield,
  Trash2,
  Unlink,
  UserPlus,
  Users,
} from "lucide-react";
import { ipc } from "../../lib/ipc";
import { dispatchConchDeepLink } from "../../lib/deepLinks";
import { useI18nStore, tr } from "../../lib/i18n";
import {
  teamData,
  teamFields,
  teamKinds,
  teamRoles,
  type TeamAudit,
  type TeamKind,
  type TeamMember,
  type TeamPage,
  type TeamResource,
  type TeamRole,
  type TeamSpace,
} from "../../lib/team";
import { useSessionStore } from "../../stores/sessions";
import { Select } from "../Select";
import { OfflineTeamBundleCard } from "./OfflineTeamBundleCard";

const TEAM_ROLE_EN: Record<TeamRole, string> = { viewer: "Viewer", editor: "Editor", admin: "Admin" };
const TEAM_KIND_EN: Record<TeamKind, string> = {
  host: "Host",
  template: "Command Template",
  project: "Project Profile",
  kubeView: "Shared K8s View",
  aiTemplate: "AI Inspection Template",
  windowLayout: "Window Layout",
};
const TEAM_FIELD_EN: Record<string, string> = {
  host: "Host Address",
  port: "Port",
  username: "Username",
  group: "Group",
  command: "Command",
  description: "Purpose & Impact",
  directory: "Absolute Project Directory",
  deployment: "Deployment Method",
  service: "Service / Container Name",
  instructions: "Instructions",
  kind: "Resource Kind (e.g. pods / deployments / events)",
  namespace: "Namespace (blank for all)",
  query: "Filter / Search Query",
  notes: "Notes",
  targetKind: "Target Kind (e.g. pods / nodes / host)",
  prompt: "AI Diagnostic Prompt Template",
  tabs: "Window Tabs (e.g. prod:overview,prod:events)",
};

const primaryBtn = "ui-btn ui-btn-primary";
const secondaryBtn = "ui-btn ui-btn-secondary";
const dangerBtn = "ui-btn ui-btn-danger";
const fieldCls =
  "conch-input-glass mt-1.5 w-full rounded-md px-3 py-1.5 text-xs text-neutral-100 placeholder:text-weak disabled:opacity-50";

const roleBadgeCls: Record<TeamRole, string> = {
  admin: "border-warn/30 bg-warn/12 text-warn",
  editor: "border-white/[0.14] bg-raised text-neutral-200",
  viewer: "border-edge bg-bg text-weak",
};

export function TeamPanel({ locked, setBusy }: { locked: boolean; setBusy: (busy: boolean) => void }) {
  const en = useI18nStore((s) => s.locale === "en");
  const roleOptions = en
    ? teamRoles.map((r) => ({ ...r, label: TEAM_ROLE_EN[r.value as TeamRole] ?? r.label }))
    : teamRoles;
  const kindOptions = en
    ? teamKinds.map((k) => ({ ...k, label: TEAM_KIND_EN[k.value as TeamKind] ?? k.label }))
    : teamKinds;
  const roleLabel = (role: TeamRole) => roleOptions.find((r) => r.value === role)?.label ?? role;
  const kindLabel = (k: TeamKind) => kindOptions.find((x) => x.value === k)?.label ?? k;
  const [url, setUrl] = useState("");
  const [token, setToken] = useState("");
  const [loaded, setLoaded] = useState(false);
  const [connected, setConnected] = useState<Awaited<ReturnType<typeof ipc.teamStatus>>>(null);
  const [useSystemCa, setUseSystemCa] = useState(false);
  const caInput = useRef<HTMLInputElement>(null);
  const https = url.trim().toLowerCase().startsWith("https://");
  const savedCa = connected?.customCa && connected.url === url.trim().replace(/\/$/, "");
  const [me, setMe] = useState<TeamMember | null>(null);
  const [spaces, setSpaces] = useState<TeamSpace[]>([]);
  const [activeSpaceId, setActiveSpaceId] = useState<string>("default");
  const [newSpaceName, setNewSpaceName] = useState("");
  const [newSpaceDesc, setNewSpaceDesc] = useState("");
  const [creatingSpace, setCreatingSpace] = useState(false);
  const [resources, setResources] = useState<TeamResource[]>([]);
  const [next, setNext] = useState<number | null>(null);
  const [members, setMembers] = useState<TeamMember[]>([]);
  const [roles, setRoles] = useState<Record<string, { role: TeamRole; revision: number }>>({});
  const [audit, setAudit] = useState<TeamAudit[]>([]);
  const [auditNext, setAuditNext] = useState<number | null>(null);
  const [name, setName] = useState("");
  const [kind, setKind] = useState<TeamKind>("host");
  const [draft, setDraft] = useState<Record<string, string>>({ port: "22" });
  const [editing, setEditing] = useState<TeamResource | null>(null);
  const [memberName, setMemberName] = useState("");
  const [memberRole, setMemberRole] = useState<TeamRole>("viewer");
  const [issued, setIssued] = useState("");
  const [busy, setLocalBusy] = useState(false);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  const running = useRef(false);
  const alive = useRef(true);
  const disabled = busy || locked || !loaded;
  const createId = useRef(crypto.randomUUID().replace(/-/g, ""));
  const active = useSessionStore((s) => s.tabs.find((t) => t.id === s.activeId));
  const request = ipc.teamRequest;

  async function task(run: () => Promise<void>) {
    if (running.current || locked) return;
    running.current = true;
    setLocalBusy(true);
    setBusy(true);
    setError("");
    setMessage("");
    setIssued("");
    try {
      await run();
    } catch (e) {
      if (alive.current) setError(String(e));
    } finally {
      running.current = false;
      if (alive.current) setLocalBusy(false);
      setBusy(false);
    }
  }

  async function refresh(targetSpaceId?: string) {
    setResources([]);
    setMembers([]);
    setAudit([]);
    setNext(null);
    setAuditNext(null);
    setMe(null);
    const current = await request<TeamMember>("GET", "/v1/me");
    if (!alive.current) return;
    setMe(current);
    let resolvedSpace = targetSpaceId ?? activeSpaceId;
    let hasSpaces = false;
    try {
      const spaceResp = await request<{ items: TeamSpace[] }>("GET", "/v1/spaces");
      if (alive.current && Array.isArray(spaceResp?.items) && spaceResp.items.length > 0) {
        hasSpaces = true;
        setSpaces(spaceResp.items);
        if (!spaceResp.items.some((s) => s.id === resolvedSpace)) {
          resolvedSpace = spaceResp.items[0]?.id ?? "default";
          setActiveSpaceId(resolvedSpace);
        }
      }
    } catch {
      if (alive.current) setSpaces([]);
    }
    const listPath = hasSpaces ? `/v1/resources?space=${resolvedSpace}` : "/v1/resources";
    const page = await request<TeamPage<TeamResource>>("GET", listPath);
    if (!alive.current) return;
    setResources(page.items);
    setNext(page.next);
    if (current.role === "admin") {
      const people = await request<{ items: TeamMember[] }>("GET", "/v1/members");
      if (!alive.current) return;
      setMembers(people.items);
      const log = await request<TeamPage<TeamAudit>>("GET", "/v1/audit");
      if (!alive.current) return;
      setAudit(log.items);
      setAuditNext(log.next);
    }
  }

  useEffect(() => {
    alive.current = true;
    void ipc
      .teamStatus()
      .then(async (cfg) => {
        if (!alive.current) return;
        setLoaded(true);
        if (cfg) {
          setUrl(cfg.url);
          setConnected(cfg);
          await task(refresh);
        }
      })
      .catch((e) => {
        if (alive.current) {
          setLoaded(true);
          setError(String(e));
        }
      });
    return () => {
      alive.current = false;
    };
  }, []);

  function clear() {
    setEditing(null);
    setName("");
    setDraft({ port: "22" });
    createId.current = crypto.randomUUID().replace(/-/g, "");
  }

  function edit(r: TeamResource) {
    setEditing(r);
    setKind(r.kind);
    setName(r.name);
    setDraft(Object.fromEntries(Object.entries(r.data).map(([k, v]) => [k, String(v)])));
  }

  const writable = !!me && me.role !== "viewer";

  return (
    <div className="space-y-4 text-xs">
      {/* 1. Team Connection Card */}
      <form
        className="space-y-4 ui-card p-4"
        aria-label={tr(en, "vault.teamConnection")}
        onSubmit={(e) => {
          e.preventDefault();
          void task(async () => {
            const systemOnly = savedCa && useSystemCa;
            const file = https && !systemOnly ? caInput.current?.files?.[0] : undefined;
            if (file && file.size > 64 * 1024) throw new Error(tr(en, "vault.caFileCannotExceed64"));
            const caPem = systemOnly ? "" : file ? await file.text() : undefined;
            if (file && !caPem?.trim()) throw new Error(tr(en, "vault.caFileIsEmptyPlease"));
            await ipc.teamConnect(url, token, caPem);
            setToken("");
            setUseSystemCa(false);
            if (caInput.current) caInput.current.value = "";
            const cfg = await ipc.teamStatus();
            setConnected(cfg);
            if (cfg) setUrl(cfg.url);
            clear();
            await refresh();
            setMessage(tr(en, "vault.teamConnectionSavedCredentialsAre"));
          });
        }}
      >
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-2">
            <Link2 size={14} className="shrink-0 text-weak" aria-hidden="true" />
            <h3 className="text-xs font-semibold text-neutral-100">
              {tr(en, "vault.unifiedTeamCollaborationShellKuberne")}
            </h3>
          </div>
          {connected && (
            <span className="inline-flex shrink-0 items-center gap-1.5 rounded-md border border-ok/30 bg-ok/12 px-2 py-0.5 text-[10px] font-medium text-ok">
              <span aria-hidden="true" className="h-1.5 w-1.5 rounded-full bg-ok" />
              {tr(en, "status.open")}
            </span>
          )}
        </div>

        <div className="settings-columns grid gap-4 border-t border-edge pt-3.5">
          <label className="block min-w-0">
            <span className="block text-[11px] font-medium text-neutral-300">
              {tr(en, "vault.teamServerUrl")}
            </span>
            <input
              aria-label={tr(en, "vault.teamServerUrl")}
              className={`${fieldCls} font-mono`}
              value={url}
              placeholder="https://team.example.com"
              disabled={disabled}
              onChange={(e) => setUrl(e.target.value)}
            />
          </label>
          <label className="block min-w-0">
            <span className="block text-[11px] font-medium text-neutral-300">
              {tr(en, "vault.accessCredential")}
            </span>
            <input
              aria-label={tr(en, "vault.teamAccessCredential")}
              type="password"
              autoComplete="off"
              className={`${fieldCls} font-mono`}
              value={token}
              maxLength={256}
              placeholder={tr(en, "vault.enterTeamAccessToken")}
              disabled={disabled}
              onChange={(e) => setToken(e.target.value)}
            />
          </label>
        </div>

        {https && (
          <div className="space-y-3 border-t border-edge pt-3.5">
            <label className="block min-w-0">
              <span className="block text-[11px] font-medium text-neutral-300">
                {tr(en, "vault.enterpriseCaCertificateOptional")}
              </span>
              <input
                ref={caInput}
                aria-describedby="team-ca-hint"
                type="file"
                accept=".pem,.crt,.cer"
                className="mt-2 block w-full text-xs text-weak file:mr-3 file:rounded-md file:border file:border-edge file:bg-raised file:px-3 file:py-1.5 file:text-xs file:text-neutral-200 hover:file:bg-white/[0.1] disabled:opacity-50"
                disabled={disabled || !!(savedCa && useSystemCa)}
              />
            </label>
            <p id="team-ca-hint" className="text-[11px] text-weak">
              {en
                ? `PEM format, up to 64 KiB. Used only to verify this team server.${savedCa ? " Enterprise CA saved for this URL." : ""}`
                : `PEM 格式，最多 64 KiB。证书仅用于验证此团队服务地址。${savedCa ? " 当前地址已保存企业 CA。" : ""}`}
            </p>
            {savedCa && (
              <label className="flex cursor-pointer items-center justify-between gap-3 border-t border-edge pt-3 text-xs text-neutral-200">
                <span>{tr(en, "vault.useSystemCertificatesInstead")}</span>
                <input
                  type="checkbox"
                  className="conch-switch"
                  checked={useSystemCa}
                  disabled={disabled}
                  onChange={(event) => setUseSystemCa(event.target.checked)}
                />
              </label>
            )}
          </div>
        )}

        <div className="flex flex-wrap items-center gap-2 border-t border-edge pt-3.5">
          <button className={primaryBtn} disabled={disabled || !url.trim() || !token.trim()} type="submit">
            {tr(en, "vault.verifyConnect")}
          </button>
          {connected && (
            <>
              <button
                type="button"
                className={secondaryBtn}
                disabled={disabled}
                onClick={() => void task(refresh)}
              >
                <RefreshCw size={12} aria-hidden="true" />
                {tr(en, "vault.refreshTeamData")}
              </button>
              <button
                type="button"
                className={dangerBtn}
                disabled={disabled}
                onClick={() =>
                  void task(async () => {
                    await ipc.teamDisconnect();
                    setConnected(null);
                    setUseSystemCa(false);
                    setMe(null);
                    setResources([]);
                    setMembers([]);
                    setAudit([]);
                    setToken("");
                    clear();
                    setMessage(tr(en, "vault.disconnectedFromTeamServerLocally"));
                  })
                }
              >
                <Unlink size={12} aria-hidden="true" />
                {tr(en, "vault.disconnectTeam")}
              </button>
            </>
          )}
        </div>

        {connected && (
          <div className="flex flex-wrap items-center gap-2 border-t border-edge pt-3 text-[11px] text-weak">
            <Shield size={12} className="shrink-0 text-ok" aria-hidden="true" />
            <p className="break-all">
              {tr(en, "vault.connectedTo")}
              <span className="font-mono text-neutral-200">{connected.url}</span>
              {connected.customCa ? tr(en, "vault.enterpriseCa") : ""}
              {me ? ` · ${me.name} · ${roleLabel(me.role)}` : ""}
            </p>
          </div>
        )}
      </form>

      {/* 1.5. Open-Source Self-Hosted Spaces Switcher */}
      {me && spaces.length > 0 && (
        <section aria-label={tr(en, "team.spaces.ariaLabel")} className="space-y-3 ui-card p-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <Layers size={14} className="shrink-0 text-weak" aria-hidden="true" />
              <h4 className="text-xs font-semibold text-neutral-100">{tr(en, "team.spaces.title")}</h4>
              <span className="rounded-md border border-edge bg-raised px-1.5 py-0.5 font-mono text-[10px] text-weak tabular-nums">
                {spaces.length}
              </span>
            </div>
            {me.role === "admin" && (
              <button
                type="button"
                className={secondaryBtn}
                disabled={disabled}
                onClick={() => setCreatingSpace((v) => !v)}
              >
                <Plus size={12} aria-hidden="true" />
                {tr(en, "team.spaces.new")}
              </button>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            {spaces.map((sp) => {
              const selected = sp.id === activeSpaceId;
              return (
                <div
                  key={sp.id}
                  className={`inline-flex items-center gap-1 rounded-md border px-2.5 py-1 text-[11px] transition-colors ${
                    selected
                      ? "border-accent/50 bg-accent/12 text-neutral-100"
                      : "border-edge bg-bg text-neutral-300 hover:bg-raised"
                  }`}
                >
                  <button
                    type="button"
                    disabled={disabled}
                    className="inline-flex items-center gap-1.5"
                    title={sp.description || sp.name}
                    onClick={() => {
                      setActiveSpaceId(sp.id);
                      clear();
                      void task(() => refresh(sp.id));
                    }}
                  >
                    <span className="font-medium">{sp.name}</span>
                    <span className="font-mono text-[10px] text-weak tabular-nums">{sp.resourceCount}</span>
                  </button>
                  {me.role === "admin" && sp.id !== "default" && sp.resourceCount === 0 && (
                    <button
                      type="button"
                      disabled={disabled}
                      aria-label={tr(en, "team.spaces.deleteAria", { name: sp.name })}
                      className="ml-0.5 rounded p-0.5 text-weak hover:text-danger"
                      onClick={() =>
                        void task(async () => {
                          await request("DELETE", `/v1/spaces/${sp.id}`, {});
                          const nextId = activeSpaceId === sp.id ? "default" : activeSpaceId;
                          setActiveSpaceId(nextId);
                          await refresh(nextId);
                          setMessage(tr(en, "team.spaces.deleted", { name: sp.name }));
                        })
                      }
                    >
                      <Trash2 size={11} aria-hidden="true" />
                    </button>
                  )}
                </div>
              );
            })}
          </div>
          {creatingSpace && me.role === "admin" && (
            <div className="grid gap-2 border-t border-edge pt-3 sm:grid-cols-[minmax(0,1fr)_minmax(0,1.4fr)_auto]">
              <input
                aria-label={tr(en, "team.spaces.nameAria")}
                className={`${fieldCls} mt-0`}
                maxLength={64}
                placeholder={tr(en, "team.spaces.namePlaceholder")}
                value={newSpaceName}
                disabled={disabled}
                onChange={(e) => setNewSpaceName(e.target.value)}
              />
              <input
                aria-label={tr(en, "team.spaces.descAria")}
                className={`${fieldCls} mt-0`}
                maxLength={240}
                placeholder={tr(en, "team.spaces.descPlaceholder")}
                value={newSpaceDesc}
                disabled={disabled}
                onChange={(e) => setNewSpaceDesc(e.target.value)}
              />
              <button
                type="button"
                className={primaryBtn}
                disabled={disabled || !newSpaceName.trim()}
                onClick={() =>
                  void task(async () => {
                    const created = await request<TeamSpace>("POST", "/v1/spaces", {
                      name: newSpaceName.trim(),
                      description: newSpaceDesc.trim(),
                    });
                    setNewSpaceName("");
                    setNewSpaceDesc("");
                    setCreatingSpace(false);
                    setActiveSpaceId(created.id);
                    await refresh(created.id);
                    setMessage(tr(en, "team.spaces.created", { name: created.name }));
                  })
                }
              >
                {tr(en, "team.spaces.create")}
              </button>
            </div>
          )}
        </section>
      )}

      {/* 2. Shared Resources & Editor */}
      {me && (
        <div className="grid gap-4 lg:grid-cols-2 lg:items-start">
          <section
            aria-label={tr(en, "vault.sharedTeamResources")}
            className={`min-w-0 overflow-hidden ui-card ${writable || editing ? "" : "lg:col-span-2"}`}
          >
            <div className="flex flex-wrap items-center justify-between gap-2 border-b border-edge px-4 py-3">
              <div className="flex items-center gap-2">
                <FolderKanban size={14} className="shrink-0 text-weak" aria-hidden="true" />
                <h4 className="text-xs font-semibold text-neutral-100">{tr(en, "vault.sharedResources")}</h4>
                <span className="rounded-md border border-edge bg-raised px-1.5 py-0.5 font-mono text-[10px] text-weak tabular-nums">
                  {resources.length}
                </span>
              </div>
              {writable && (
                <button type="button" className={secondaryBtn} disabled={disabled} onClick={clear}>
                  <Plus size={12} aria-hidden="true" />
                  {tr(en, "vault.newResource")}
                </button>
              )}
            </div>

            {!resources.length ? (
              <p className="px-4 py-6 text-center text-[11px] text-weak">
                {tr(en, "vault.noSharedResourcesYet")}
              </p>
            ) : (
              <div className="divide-y divide-edge">
                {resources.map((r) => (
                  <div key={r.id} className="space-y-2 px-4 py-3 transition-colors hover:bg-raised/35">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="break-all font-medium text-neutral-100">{r.name}</span>
                      <div className="flex items-center gap-1.5">
                        <span className="rounded border border-edge bg-raised px-1.5 py-0.5 text-[10px] text-neutral-300">
                          {kindLabel(r.kind)}
                        </span>
                        <span className="rounded border border-edge bg-bg px-1.5 py-0.5 font-mono text-[10px] text-weak">
                          v{r.revision}
                        </span>
                      </div>
                    </div>
                    <div className="flex flex-wrap gap-2">
                      <button
                        type="button"
                        className={secondaryBtn}
                        disabled={disabled}
                        onClick={() =>
                          void task(async () =>
                            edit(await request<TeamResource>("GET", `/v1/resources/${r.id}`)),
                          )
                        }
                      >
                        <Pencil size={11} aria-hidden="true" />
                        {writable ? tr(en, "vault.viewEdit") : tr(en, "vault.view")}
                      </button>
                      {r.kind === "kubeView" ? (
                        <button
                          type="button"
                          className={secondaryBtn}
                          disabled={disabled}
                          onClick={() => {
                            const section = String(r.data.kind ?? "overview").trim() || "overview";
                            dispatchConchDeepLink({ kind: "view", section });
                            setMessage(tr(en, "team.spaces.openedView", { section }));
                          }}
                        >
                          <ExternalLink size={11} aria-hidden="true" />
                          {tr(en, "team.spaces.openView")}
                        </button>
                      ) : r.kind === "aiTemplate" || r.kind === "windowLayout" ? (
                        <button
                          type="button"
                          className={secondaryBtn}
                          disabled={disabled}
                          onClick={() => {
                            const copyText =
                              r.kind === "aiTemplate"
                                ? String(r.data.prompt ?? "")
                                : String(r.data.tabs ?? "");
                            void navigator.clipboard
                              ?.writeText(copyText)
                              .then(() => setMessage(tr(en, "team.spaces.copied", { name: r.name })))
                              .catch(() => {});
                          }}
                        >
                          <Copy size={11} aria-hidden="true" />
                          {r.kind === "aiTemplate"
                            ? tr(en, "team.spaces.copyPrompt")
                            : tr(en, "team.spaces.copyLayout")}
                        </button>
                      ) : (
                        <button
                          type="button"
                          className={secondaryBtn}
                          disabled={disabled || (r.kind === "project" && active?.status !== "open")}
                          onClick={() =>
                            void task(async () => {
                              const result = await ipc.teamImport(
                                r.id,
                                active?.sessionId,
                                active?.agentTarget ?? "host",
                              );
                              if (result.hostId) window.dispatchEvent(new Event("conch-hosts-changed"));
                              setMessage(result.message);
                            })
                          }
                        >
                          <Download size={11} aria-hidden="true" />
                          {r.kind === "host"
                            ? tr(en, "vault.addToLocalHosts")
                            : r.kind === "template"
                              ? tr(en, "vault.saveToCommandLibrary")
                              : tr(en, "vault.saveToCurrentProject")}
                        </button>
                      )}
                    </div>
                  </div>
                ))}
              </div>
            )}

            {next !== null && (
              <div className="border-t border-edge bg-bg/40 px-4 py-3">
                <button
                  type="button"
                  className={secondaryBtn}
                  disabled={disabled}
                  onClick={() =>
                    void task(async () => {
                      const page = await request<TeamPage<TeamResource>>(
                        "GET",
                        spaces.length > 0
                          ? `/v1/resources?space=${activeSpaceId}&after=${next}`
                          : `/v1/resources?after=${next}`,
                      );
                      setResources((previous) => [
                        ...previous,
                        ...page.items.filter((r) => !previous.some((p) => p.id === r.id)),
                      ]);
                      setNext(page.next);
                    })
                  }
                >
                  {tr(en, "vault.loadMoreResources")}
                </button>
              </div>
            )}
          </section>

          {(writable || editing) && (
            <form
              aria-label={tr(en, "vault.editSharedResource")}
              className="min-w-0 space-y-3.5 ui-card p-4"
              onSubmit={(e) => {
                e.preventDefault();
                void task(async () => {
                  const value = { kind, name, data: teamData(kind, draft) };
                  if (editing) {
                    await request("PUT", `/v1/resources/${editing.id}`, {
                      revision: editing.revision,
                      resource: value,
                    });
                  } else {
                    const payload: Record<string, unknown> = { ...value, id: createId.current };
                    if (spaces.length > 0 && activeSpaceId && activeSpaceId !== "default") {
                      payload.spaceId = activeSpaceId;
                    }
                    await request("POST", "/v1/resources", payload);
                  }
                  clear();
                  await refresh();
                  setMessage(tr(en, "vault.sharedResourceSaved"));
                });
              }}
            >
              <div className="flex items-center gap-2 border-b border-edge pb-3">
                <Pencil size={13} className="shrink-0 text-weak" aria-hidden="true" />
                <h4 className="text-xs font-semibold text-neutral-100">
                  {editing ? tr(en, "vault.sharedResourceDetails") : tr(en, "vault.newSharedResource")}
                </h4>
              </div>

              <div className="space-y-1.5">
                <span className="block text-[11px] font-medium text-neutral-300">
                  {tr(en, "vault.resourceType")}
                </span>
                <Select
                  aria-label={tr(en, "vault.sharedResourceType")}
                  className="w-full"
                  value={kind}
                  options={kindOptions}
                  disabled={disabled || !!editing || !writable}
                  onValueChange={(v) => {
                    setKind(v as TeamKind);
                    setDraft({ port: "22" });
                  }}
                />
              </div>

              <label className="block">
                <span className="block text-[11px] font-medium text-neutral-300">
                  {tr(en, "vault.resourceName")}
                </span>
                <input
                  aria-label={tr(en, "vault.sharedResourceName")}
                  required
                  className={fieldCls}
                  maxLength={80}
                  value={name}
                  disabled={disabled || !writable}
                  onChange={(e) => setName(e.target.value)}
                />
              </label>

              {teamFields[kind].map(([key, label]) => {
                const displayLabel = en ? (TEAM_FIELD_EN[key] ?? label) : label;
                return (
                  <label key={key} className="block">
                    <span className="block text-[11px] font-medium text-neutral-300">{displayLabel}</span>
                    {["description", "instructions", "prompt", "notes", "tabs"].includes(key) ? (
                      <textarea
                        aria-label={displayLabel}
                        className={`${fieldCls} leading-5`}
                        rows={3}
                        maxLength={4000}
                        value={draft[key] ?? ""}
                        disabled={disabled || !writable}
                        onChange={(e) => setDraft({ ...draft, [key]: e.target.value })}
                      />
                    ) : (
                      <input
                        aria-label={displayLabel}
                        type={key === "port" ? "number" : "text"}
                        min={key === "port" ? 1 : undefined}
                        max={key === "port" ? 65535 : undefined}
                        required={["host", "port", "username", "command", "directory", "kind"].includes(key)}
                        className={`${fieldCls} ${["host", "port", "username", "command", "directory", "kind", "namespace"].includes(key) ? "font-mono" : ""}`}
                        maxLength={key === "command" ? 4096 : 1000}
                        value={draft[key] ?? ""}
                        disabled={disabled || !writable}
                        onChange={(e) => setDraft({ ...draft, [key]: e.target.value })}
                      />
                    )}
                  </label>
                );
              })}

              {writable && (
                <div className="flex flex-wrap items-center gap-2 border-t border-edge pt-3">
                  <button className={primaryBtn} type="submit" disabled={disabled || !name.trim()}>
                    {tr(en, "vault.saveSharedResource")}
                  </button>
                  {editing && (
                    <button
                      className={dangerBtn}
                      type="button"
                      disabled={disabled}
                      onClick={() =>
                        void task(async () => {
                          await request("DELETE", `/v1/resources/${editing.id}`, {
                            revision: editing.revision,
                          });
                          clear();
                          await refresh();
                          setMessage(tr(en, "vault.shareRevokedFutureReadsWill"));
                        })
                      }
                    >
                      <Trash2 size={12} aria-hidden="true" />
                      {tr(en, "vault.revokeShare")}
                    </button>
                  )}
                </div>
              )}
            </form>
          )}
        </div>
      )}

      {/* 3. Members & Permissions Card (Admin only) */}
      {me?.role === "admin" && (
        <section
          className="divide-y divide-edge overflow-hidden ui-card"
          aria-label={tr(en, "vault.teamMemberManagement")}
        >
          <div className="space-y-3.5 p-4">
            <div className="flex items-center gap-2">
              <Users size={14} className="shrink-0 text-weak" aria-hidden="true" />
              <h4 className="text-xs font-semibold text-neutral-100">{tr(en, "vault.membersPermissions")}</h4>
            </div>

            <form
              className="grid gap-3 pt-1 sm:grid-cols-[minmax(0,1fr)_180px_auto] sm:items-end"
              onSubmit={(e) => {
                e.preventDefault();
                void task(async () => {
                  const result = await request<{ token: string }>("POST", "/v1/members", {
                    name: memberName,
                    role: memberRole,
                  });
                  await refresh();
                  setMemberName("");
                  setIssued(result.token);
                  setMessage(tr(en, "vault.memberCreatedDeliverThisOne"));
                });
              }}
            >
              <label className="block min-w-0">
                <span className="block text-[11px] font-medium text-neutral-300">
                  {tr(en, "vault.memberName")}
                </span>
                <input
                  aria-label={tr(en, "vault.newMemberName")}
                  className={fieldCls}
                  maxLength={80}
                  placeholder={tr(en, "vault.enterMemberName")}
                  value={memberName}
                  disabled={disabled}
                  onChange={(e) => setMemberName(e.target.value)}
                />
              </label>
              <div className="space-y-1.5">
                <span className="block text-[11px] font-medium text-neutral-300">
                  {tr(en, "vault.initialRole")}
                </span>
                <Select
                  aria-label={tr(en, "vault.newMemberRole")}
                  className="w-full"
                  value={memberRole}
                  options={roleOptions}
                  disabled={disabled}
                  onValueChange={(v) => setMemberRole(v as TeamRole)}
                />
              </div>
              <button
                className={`${primaryBtn} h-[30px]`}
                type="submit"
                disabled={disabled || !memberName.trim()}
              >
                <UserPlus size={12} aria-hidden="true" />
                {tr(en, "vault.createMember")}
              </button>
            </form>
          </div>

          <div className="divide-y divide-edge">
            {members.map((m) => {
              const currentRole = roles[m.id]?.role ?? m.role;
              return (
                <div
                  key={m.id}
                  className="flex flex-wrap items-center gap-3 px-4 py-3 transition-colors hover:bg-raised/35"
                >
                  <div className="flex min-w-0 flex-1 items-center gap-2">
                    <span
                      aria-hidden="true"
                      className={`h-2 w-2 shrink-0 rounded-full ${m.active ? "bg-ok" : "bg-neutral-600"}`}
                    />
                    <span className="break-all font-medium text-neutral-100">
                      {m.name}
                      {m.active ? "" : tr(en, "vault.disabled")}
                    </span>
                    <span
                      className={`rounded-md border px-1.5 py-0.5 text-[10px] font-medium ${roleBadgeCls[m.role]}`}
                    >
                      {roleLabel(m.role)}
                    </span>
                  </div>
                  <div className="flex flex-wrap items-center gap-2">
                    <Select
                      aria-label={tr(en, "vault.roleFor", { name: m.name })}
                      value={currentRole}
                      options={roleOptions}
                      disabled={disabled || !m.active}
                      onValueChange={(v) =>
                        setRoles({ ...roles, [m.id]: { role: v as TeamRole, revision: m.revision } })
                      }
                    />
                    <button
                      type="button"
                      className={secondaryBtn}
                      disabled={disabled || !m.active || currentRole === m.role}
                      onClick={() =>
                        void task(async () => {
                          await request("PUT", `/v1/members/${m.id}`, {
                            revision: roles[m.id]?.revision,
                            role: roles[m.id]?.role,
                            active: true,
                          });
                          await refresh();
                          setRoles({});
                          setMessage(tr(en, "vault.memberRoleUpdated"));
                        })
                      }
                    >
                      {tr(en, "vault.saveRole")}
                    </button>
                    <button
                      type="button"
                      className={m.active ? dangerBtn : secondaryBtn}
                      disabled={disabled}
                      onClick={() =>
                        void task(async () => {
                          await request("PUT", `/v1/members/${m.id}`, {
                            revision: m.revision,
                            role: m.role,
                            active: !m.active,
                          });
                          await refresh();
                          setMessage(
                            m.active
                              ? tr(en, "vault.memberDisabled")
                              : tr(en, "vault.memberEnabledPleaseReissueA"),
                          );
                        })
                      }
                    >
                      {m.active ? tr(en, "common.disable") : tr(en, "common.enable")}
                    </button>
                    <button
                      type="button"
                      className={secondaryBtn}
                      disabled={disabled || !m.active}
                      onClick={() =>
                        void task(async () => {
                          const result = await request<{ token: string }>(
                            "POST",
                            `/v1/members/${m.id}/token`,
                            {
                              revision: m.revision,
                            },
                          );
                          setIssued(result.token);
                          setMessage(
                            m.id === me.id
                              ? tr(en, "vault.previousTokenRevokedCopyThe")
                              : tr(en, "vault.previousTokenRevokedDeliverThe"),
                          );
                          if (m.id !== me.id) await refresh();
                        })
                      }
                    >
                      {tr(en, "vault.reissueToken")}
                    </button>
                  </div>
                </div>
              );
            })}
          </div>

          <details className="bg-bg/40 px-4 py-3">
            <summary className="flex cursor-pointer items-center gap-2 text-xs font-medium text-neutral-200">
              <History size={13} className="text-weak" aria-hidden="true" />
              <span>{tr(en, "vault.teamAuditLoaded", { count: audit.length })}</span>
            </summary>
            <div className="mt-3 divide-y divide-edge border-t border-edge">
              {audit.map((a) => (
                <p key={a.id} className="break-all py-2 font-mono text-[11px] text-weak">
                  #{a.id} · {new Date(a.created * 1000).toLocaleString()} ·{" "}
                  {members.find((m) => m.id === a.actor)?.name ?? a.actor} · {a.action} · {a.target}
                </p>
              ))}
            </div>
            {auditNext !== null && (
              <div className="pt-2.5">
                <button
                  type="button"
                  className={secondaryBtn}
                  disabled={disabled}
                  onClick={() =>
                    void task(async () => {
                      const page = await request<TeamPage<TeamAudit>>("GET", `/v1/audit?before=${auditNext}`);
                      setAudit((previous) => [...previous, ...page.items]);
                      setAuditNext(page.next);
                    })
                  }
                >
                  {tr(en, "vault.loadOlderAudit")}
                </button>
              </div>
            )}
          </details>
        </section>
      )}

      {/* 4. One-Time Member Token Card */}
      {issued && (
        <div className="space-y-3 rounded-lg border border-warn/35 bg-panel p-4">
          <div>
            <div className="flex items-center gap-2">
              <KeyRound size={14} className="shrink-0 text-warn" aria-hidden="true" />
              <h4 className="text-xs font-semibold text-neutral-100">
                {tr(en, "vault.oneTimeMemberCredential")}
              </h4>
            </div>
            <p className="mt-0.5 text-[11px] text-weak">{tr(en, "vault.copyAndDeliverSecurelyTo")}</p>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <input
              aria-label={tr(en, "vault.oneTimeMemberCredential2")}
              className="conch-input-glass min-w-0 flex-1 rounded-md px-3 py-1.5 font-mono text-xs text-neutral-100"
              type="password"
              readOnly
              value={issued}
            />
            <button
              type="button"
              className={primaryBtn}
              onClick={() =>
                void navigator.clipboard
                  .writeText(issued)
                  .then(() => setMessage(tr(en, "vault.tokenCopiedDeliverSecurely")))
                  .catch(() => setError(tr(en, "vault.copyFailedSelectTheField")))
              }
            >
              <Copy size={12} aria-hidden="true" />
              {tr(en, "vault.copyToken")}
            </button>
          </div>
        </div>
      )}

      {busy && (
        <p role="status" className="text-xs text-weak">
          {tr(en, "vault.processingTeamRequest")}
        </p>
      )}
      {message && (
        <p
          role="status"
          className="rounded-lg border border-ok/30 bg-ok/12 px-3.5 py-2 break-all text-xs text-ok"
        >
          {message}
        </p>
      )}
      {error && (
        <p
          role="alert"
          className="rounded-lg border border-danger/30 bg-danger/12 px-3.5 py-2 break-all text-xs text-danger"
        >
          {error}
        </p>
      )}

      {/* 5. Offline Sanitized Team Bundle & Compliance Audit Export */}
      <OfflineTeamBundleCard />
    </div>
  );
}
