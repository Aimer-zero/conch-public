import { useEffect, useRef, useState } from "react";
import { ArrowLeft, ArrowRight, CircleHelp, Cloud, Search } from "lucide-react";
import { ipc } from "../../lib/ipc";
import {
  aksCloudNames,
  type AksCloud,
  type AksCluster,
  type AksPrincipalIdentity,
  type AksProfile,
  type AksSubscription,
  type KubeDiscoverySource,
} from "../../lib/kube";
import { AksIcon } from "./KubernetesIcons";
import { Select } from "../Select";
import { KubernetesCloudLogin } from "./KubernetesCloudLogin";
import { KubernetesAksPrincipalSetup, tenantGuid } from "./KubernetesAksPrincipalSetup";

const manualTenant = "__manual";
const tenantDomain = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.onmicrosoft\.com$/i;

export function KubernetesAksConnect({
  onConnect,
  onClose,
  onBusy,
  onTrack,
}: {
  onConnect: (profile: AksProfile) => void;
  onClose: () => void;
  onBusy: (busy: boolean) => void;
  onTrack?: (source: KubeDiscoverySource) => void;
}) {
  const mounted = useRef(false);
  const heading = useRef<HTMLHeadingElement>(null);
  const [subscriptions, setSubscriptions] = useState<AksSubscription[]>();
  const [cloud, setCloud] = useState<AksCloud>();
  const [principal, setPrincipal] = useState<{ identity: AksPrincipalIdentity; scope: string }>();
  const [principalSetup, setPrincipalSetup] = useState(false);
  const [knownTenants, setKnownTenants] = useState<Record<string, string>>({});
  const [tenantMode, setTenantMode] = useState("");
  const [tenantInput, setTenantInput] = useState("");
  const [resolvedTenant, setResolvedTenant] = useState("");
  const [subscription, setSubscription] = useState("");
  const [clusters, setClusters] = useState<AksCluster[]>();
  const [selected, setSelected] = useState<number>();
  const [action, setAction] = useState("");
  const [connecting, setConnecting] = useState(false);
  const [signingIn, setSigningIn] = useState(false);
  const [error, setError] = useState("");
  const busy = !!action || signingIn || principalSetup;
  const cluster = selected !== undefined ? clusters?.[selected] : undefined;
  const tenant = tenantMode === manualTenant ? tenantInput.trim().toLowerCase() : tenantMode;
  const scopedId = tenantMode !== manualTenant || tenantGuid.test(tenant) ? tenant : resolvedTenant;
  const tenantValid = tenantMode !== manualTenant || tenantGuid.test(tenant) || tenantDomain.test(tenant);
  const readBlocked = busy || (!!tenantMode && !scopedId);

  useEffect(() => {
    mounted.current = true;
    heading.current?.focus();
    return () => {
      mounted.current = false;
    };
  }, []);

  async function request<T>(
    label: string,
    load: () => Promise<T>,
    apply: (data: T) => void,
    savesConnection = false,
  ) {
    if (action) return;
    setError("");
    setAction(label);
    if (savesConnection) {
      setConnecting(true);
      onBusy(true);
    }
    try {
      const result = await load();
      if (mounted.current) apply(result);
    } catch (reason) {
      if (mounted.current) setError(String(reason));
    } finally {
      if (mounted.current) {
        setAction("");
        if (savesConnection) setConnecting(false);
      }
      if (savesConnection) onBusy(false);
    }
  }

  function resetSubscriptions() {
    setSubscriptions(undefined);
    setSubscription("");
    setClusters(undefined);
    setSelected(undefined);
  }

  function readSubscriptions(tenantId?: string, environment = cloud, principalScope = principal?.scope) {
    resetSubscriptions();
    void request(
      "正在读取订阅",
      () =>
        principalScope
          ? ipc.aksSubscriptions(tenantId, environment, principalScope)
          : ipc.aksSubscriptions(tenantId, environment),
      (rows) => {
        setSubscriptions(rows);
        setKnownTenants((previous) => {
          const next = { ...previous };
          if (tenantId) next[tenantId] ??= "";
          for (const row of rows) {
            const id = row.tenantId.toLowerCase();
            if (tenantGuid.test(id) || tenantDomain.test(id)) next[id] = row.tenantName || next[id] || "";
          }
          return next;
        });
      },
    );
  }

  function resetIdentity() {
    setPrincipal(undefined);
    setKnownTenants({});
    setTenantMode("");
    setTenantInput("");
    setResolvedTenant("");
    setError("");
    resetSubscriptions();
  }

  return (
    <section aria-labelledby="aks-connect-heading" className="mx-auto w-full max-w-2xl p-4">
      <button
        type="button"
        className="toolbar-button -ml-2 mb-3"
        disabled={connecting || signingIn || principalSetup}
        onClick={onClose}
      >
        <ArrowLeft size={14} aria-hidden="true" />
        返回添加集群
      </button>
      <h2
        id="aks-connect-heading"
        ref={heading}
        tabIndex={-1}
        className="flex items-center gap-2 border-b border-edge pb-3 text-sm font-semibold outline-none"
      >
        <AksIcon size={16} />
        连接 Azure AKS
      </h2>
      <div className="space-y-3 py-3">
        <div className="max-w-md text-xs">
          <p className="mb-1.5 text-weak">Azure 云环境</p>
          <Select
            aria-label="Azure 云环境"
            className="w-full"
            value={cloud ?? ""}
            disabled={busy}
            options={[
              { value: "", label: "使用本机 Azure CLI" },
              ...Object.entries(aksCloudNames).map(([value, label]) => ({ value, label })),
            ]}
            onValueChange={(value) => {
              setCloud(value ? (value as AksCloud) : undefined);
              resetIdentity();
            }}
          />
        </div>
        <div className="flex flex-wrap items-end gap-2 text-xs">
          <div className="min-w-0 max-w-md flex-1 basis-56">
            <p className="mb-1.5 text-weak">Azure 租户</p>
            <Select
              aria-label="Azure 租户"
              className="w-full"
              value={tenantMode}
              disabled={busy || !!principal}
              searchLabel="搜索 Azure 租户"
              options={[
                { value: "", label: "全部已登录租户" },
                ...Object.entries(knownTenants)
                  .sort(([a], [b]) => a.localeCompare(b))
                  .map(([id, name]) => ({ value: id, label: name ? `${name} · ${id}` : id })),
                { value: manualTenant, label: "输入租户 ID 或域名" },
              ]}
              onValueChange={(value) => {
                setTenantMode(value);
                setTenantInput("");
                setResolvedTenant("");
                setError("");
                if (value === manualTenant) resetSubscriptions();
                else readSubscriptions(value || undefined);
              }}
            />
          </div>
          {tenantMode === manualTenant && (
            <div className="min-w-0 max-w-md flex-1 basis-56">
              <label htmlFor="aks-directory-identifier" className="mb-1.5 block text-weak">
                租户 ID 或域名
              </label>
              <input
                id="aks-directory-identifier"
                className="w-full rounded border border-edge bg-raised px-2 py-1.5"
                value={tenantInput}
                placeholder="例如 contoso.onmicrosoft.com"
                disabled={busy}
                aria-invalid={!!tenant && !tenantValid}
                autoCapitalize="none"
                spellCheck={false}
                onChange={(event) => {
                  setTenantInput(event.target.value);
                  setResolvedTenant("");
                  setError("");
                  resetSubscriptions();
                }}
              />
            </div>
          )}
        </div>
        {tenantMode === manualTenant &&
          (scopedId && tenantDomain.test(tenant) ? (
            <p className="break-all text-xs text-weak">已确认租户 · {scopedId}</p>
          ) : !tenantValid && !!tenant ? (
            <p className="text-xs text-warn">请输入租户 GUID 或 .onmicrosoft.com 域名。</p>
          ) : tenantDomain.test(tenant) ? (
            <p className="text-xs text-weak">登录后确认域名对应的租户，再读取订阅。</p>
          ) : null)}
        <div className="flex flex-wrap items-center gap-2">
          {!principal && (
            <KubernetesCloudLogin
              provider="aks"
              tenant={tenant || undefined}
              cloud={cloud}
              disabled={busy || !tenantValid}
              onBusy={(value) => {
                setSigningIn(value);
                onBusy(value);
                if (value) setError("");
              }}
              onAuthenticated={(tenantId) => {
                if (tenant && !tenantId) {
                  resetSubscriptions();
                  setError("无法确认已登录的 Azure 租户。");
                  return;
                }
                setResolvedTenant(tenantId ?? "");
                readSubscriptions(tenantId);
              }}
            />
          )}
          <button
            type="button"
            className="toolbar-button border border-edge bg-raised"
            disabled={busy}
            onClick={() => setPrincipalSetup(true)}
          >
            {principal ? "重新登录服务主体" : "使用服务主体登录"}
          </button>
          {principal && (
            <button type="button" className="toolbar-button" disabled={busy} onClick={resetIdentity}>
              切换到用户登录
            </button>
          )}
          <button
            type="button"
            className="toolbar-button border border-edge bg-raised"
            disabled={readBlocked}
            onClick={() => readSubscriptions(scopedId || undefined)}
          >
            <Cloud size={14} aria-hidden="true" />
            {subscriptions ? "重新读取 Azure 订阅" : "读取 Azure 订阅"}
          </button>
        </div>
        {principal && <p className="break-all text-xs text-weak">服务主体 · {principal.identity.clientId}</p>}
        {subscriptions?.length === 0 && (
          <p role="status" className="text-xs text-warn">
            {tenantMode
              ? "指定租户没有可用订阅。请确认已登录该租户并具有订阅访问权限。"
              : "当前账户没有可用订阅。请核对 Azure CLI 的登录账户和租户。"}
          </p>
        )}
        {!!subscriptions?.length && (
          <div className="flex flex-wrap items-end gap-2">
            <div className="min-w-0 flex-1 basis-56 text-xs">
              <p className="mb-1.5 text-weak">Azure 订阅</p>
              <Select
                aria-label="Azure 订阅"
                className="w-full"
                value={subscription}
                disabled={busy}
                options={subscriptions.map((item) => ({
                  value: item.id,
                  label: `${item.name || "Azure 订阅"} · ${item.id.slice(0, 8)}`,
                }))}
                onValueChange={(value) => {
                  setSubscription(value);
                  setClusters(undefined);
                  setSelected(undefined);
                  setError("");
                }}
              />
            </div>
            <button
              type="button"
              className="toolbar-button"
              disabled={!subscription || busy}
              onClick={() => {
                setClusters(undefined);
                setSelected(undefined);
                void request(
                  "正在查找集群",
                  () =>
                    principal
                      ? ipc.aksClusters(subscription, scopedId || undefined, cloud, principal.scope)
                      : ipc.aksClusters(subscription, scopedId || undefined, cloud),
                  setClusters,
                );
              }}
            >
              <Search size={14} aria-hidden="true" />
              查找 AKS 集群
            </button>
            {onTrack && (
              <button
                type="button"
                className="toolbar-button"
                disabled={!subscription || busy}
                onClick={() =>
                  onTrack({
                    provider: "aks",
                    subscription,
                    tenant: scopedId || undefined,
                    cloud,
                    ...(principal && { principal: principal.scope }),
                  })
                }
              >
                持续发现此订阅
              </button>
            )}
          </div>
        )}
        {action && (
          <p role="status" className="text-xs text-weak">
            {action}…
          </p>
        )}
        {error && (
          <p
            role="alert"
            className="break-words rounded border border-danger/30 px-3 py-2 text-xs leading-5 text-danger"
          >
            {error}
          </p>
        )}
        {clusters && (
          <section aria-label="订阅中的 AKS 集群" className="overflow-hidden rounded-md border border-edge">
            <div className="flex justify-between gap-2 border-b border-edge bg-sidebar px-3 py-2 text-xs text-weak">
              <span>AKS 集群</span>
              <span>资源组</span>
            </div>
            {clusters.length ? (
              <ul className="max-h-60 divide-y divide-edge overflow-y-auto">
                {clusters.map((item, index) => (
                  <li key={`${item.resourceGroup}/${item.name}`}>
                    <button
                      type="button"
                      aria-pressed={index === selected}
                      disabled={busy}
                      className={`grid w-full grid-cols-2 items-start gap-2 border-l-2 px-3 py-2.5 text-left text-xs hover:bg-raised/70 ${index === selected ? "border-accent bg-raised" : "border-transparent"}`}
                      onClick={() => setSelected(index)}
                    >
                      <span className="flex min-w-0 items-center gap-2 break-all">
                        <AksIcon size={14} className="shrink-0 text-accent" />
                        {item.name}
                      </span>
                      <span className="break-all text-right text-weak">{item.resourceGroup}</span>
                    </button>
                  </li>
                ))}
              </ul>
            ) : (
              <p className="px-3 py-4 text-xs text-weak">这个订阅下没有可见的 AKS 集群。</p>
            )}
          </section>
        )}
        {cluster && (
          <button
            type="button"
            className="toolbar-button border border-accent/50 bg-accent/10 text-accent"
            disabled={busy}
            onClick={() => void request("正在保存连接", () => ipc.aksImport(cluster), onConnect, true)}
          >
            连接 {cluster.name}
            <ArrowRight size={14} aria-hidden="true" />
          </button>
        )}
      </div>
      <p className="flex gap-2 border-t border-edge pt-3 text-xs leading-5 text-weak">
        <CircleHelp size={14} className="mt-0.5 shrink-0" aria-hidden="true" />
        <span>
          Conch 为所选集群单独保存用户凭据。使用 Microsoft Entra ID 的集群需要本机 <code>kubelogin</code>。
        </span>
      </p>
      {principalSetup && (
        <KubernetesAksPrincipalSetup
          cloud={cloud ?? "public"}
          initial={principal?.identity}
          onBusy={onBusy}
          onClose={() => setPrincipalSetup(false)}
          onAuthenticated={(identity, scope) => {
            const environment = cloud ?? "public";
            setPrincipalSetup(false);
            setCloud(environment);
            setPrincipal({ identity, scope });
            setKnownTenants({ [identity.tenantId]: "" });
            setTenantMode(identity.tenantId);
            setTenantInput("");
            setResolvedTenant("");
            readSubscriptions(identity.tenantId, environment, scope);
          }}
        />
      )}
    </section>
  );
}
