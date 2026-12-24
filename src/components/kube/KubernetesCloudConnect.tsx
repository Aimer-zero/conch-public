import { useEffect, useRef, useState } from "react";
import { ArrowLeft, Cloud, Plus, RefreshCw, Shield } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import { ipc } from "../../lib/ipc";
import type {
  KubeCloudCluster,
  KubeCloudConnection,
  KubeCloudProvider,
  KubeDiscoverySource,
} from "../../lib/kube";
import { Select } from "../Select";
import { KubernetesCloudLogin } from "./KubernetesCloudLogin";
import { KubernetesEksProfileSetup } from "./KubernetesEksProfileSetup";
import { KubernetesEksRoleSetup } from "./KubernetesEksRoleSetup";
import { KubernetesEksRoleSession, useEksRoleProfile } from "./KubernetesEksRoleSession";
import { KubernetesEksAccessSetup } from "./KubernetesEksAccessSetup";

export const cloudNames = { eks: "AWS EKS", gke: "Google GKE" };
const all = "__all";
const manual = "__manual";
const accessRegionKey = (profile: string) => `conch.kube.aws.region.${profile}`;
function rememberedAccessRegion(profile: string) {
  try {
    const region = localStorage.getItem(accessRegionKey(profile));
    return region && /^[a-z][a-z0-9-]*$/.test(region) ? region : undefined;
  } catch {
    return undefined;
  }
}
export function KubernetesCloudConnect({
  provider,
  onConnected,
  onBusy,
  onClose,
  onTrack,
}: {
  provider: KubeCloudProvider;
  onConnected: (connection: KubeCloudConnection) => void;
  onBusy: (busy: boolean) => void;
  onClose: () => void;
  onTrack?: (source: KubeDiscoverySource) => void;
}) {
  const { t } = useI18n();
  const [accounts, setAccounts] = useState<string[]>([]);
  const [account, setAccount] = useState("");
  const [identities, setIdentities] = useState<string[]>([]);
  const [googleAccount, setGoogleAccount] = useState("");
  const [loadingIdentities, setLoadingIdentities] = useState(provider === "gke");
  const [identityError, setIdentityError] = useState("");
  const [regions, setRegions] = useState<string[]>([]);
  const [region, setRegion] = useState(all);
  const [loadingRegions, setLoadingRegions] = useState(false);
  const [regionError, setRegionError] = useState("");
  const [location, setLocation] = useState("");
  const [rows, setRows] = useState<KubeCloudCluster[]>();
  const [failedRegions, setFailedRegions] = useState<string[]>([]);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [mutating, setMutating] = useState(false);
  const [signingIn, setSigningIn] = useState(false);
  const [setup, setSetup] = useState<"sso" | "role" | "access">();
  const [verifiedAccess, setVerifiedAccess] = useState<{
    profile: string;
    region: string;
    account: string;
  }>();
  const [roleSession, setRoleSession] = useState<string>();
  const [version, reload] = useState(0);
  const current = useRef(0);
  const previousIdentities = useRef<string[]>([]);
  const findNewIdentity = useRef(false);
  const heading = useRef<HTMLHeadingElement>(null);
  const roleProfile = useEksRoleProfile(provider === "eks" ? account : undefined);
  const bootstrapRegion =
    provider === "eks" && account
      ? verifiedAccess?.profile === account
        ? verifiedAccess.region
        : rememberedAccessRegion(account)
      : undefined;
  const wholeProfile = provider === "eks" && region === all;
  const selectedRegion = region === manual ? location.trim() : region;
  const canDiscover =
    !busy &&
    !signingIn &&
    (!loadingRegions || region === manual) &&
    !loadingIdentities &&
    !!account &&
    (provider === "gke" ? !!googleAccount : wholeProfile ? !!regions.length : !!selectedRegion);
  function clearResults() {
    setRows(undefined);
    setFailedRegions([]);
  }
  useEffect(() => {
    heading.current?.focus();
  }, []);
  useEffect(() => {
    if (provider !== "gke") return;
    let active = true;
    setLoadingIdentities(true);
    setIdentityError("");
    void ipc
      .kubeGkeIdentities()
      .then(
        (items) => {
          if (!active) return;
          const added = findNewIdentity.current
            ? items.filter((item) => !previousIdentities.current.includes(item))
            : [];
          findNewIdentity.current = false;
          previousIdentities.current = items;
          setIdentities(items);
          setGoogleAccount((value) =>
            added.length === 1
              ? added[0]
              : items.includes(value)
                ? value
                : items.length === 1
                  ? items[0]
                  : "",
          );
        },
        (reason) => {
          if (!active) return;
          setIdentities([]);
          setGoogleAccount("");
          setIdentityError(String(reason));
        },
      )
      .finally(() => {
        if (active) setLoadingIdentities(false);
      });
    return () => {
      active = false;
    };
  }, [provider, version]);

  useEffect(() => {
    const id = ++current.current;
    setError("");
    clearResults();
    if (provider === "gke" && (loadingIdentities || !googleAccount)) {
      setAccounts([]);
      setAccount("");
      setBusy(false);
      return;
    }
    setBusy(true);
    const request =
      provider === "gke" ? ipc.kubeCloudAccounts(provider, googleAccount) : ipc.kubeCloudAccounts(provider);
    void request
      .then(
        (items) => {
          if (id !== current.current) return;
          setAccounts(items);
          setAccount((value) =>
            items.includes(value) ? value : provider === "eks" || items.length === 1 ? (items[0] ?? "") : "",
          );
        },
        (reason) => {
          if (id !== current.current) return;
          setAccounts([]);
          setAccount("");
          setError(String(reason));
        },
      )
      .finally(() => {
        if (id === current.current) setBusy(false);
      });
    return () => {
      current.current++;
    };
  }, [provider, version, googleAccount, loadingIdentities]);

  useEffect(() => {
    if (provider !== "eks" || !account || roleSession) {
      setLoadingRegions(false);
      return;
    }
    let active = true;
    setLoadingRegions(true);
    setRegionError("");
    setRegions([]);
    const read = bootstrapRegion ? ipc.kubeEksRegions(account, bootstrapRegion) : ipc.kubeEksRegions(account);
    void read
      .then(
        (items) => {
          if (!active) return;
          setRegions(items);
          setRegion((value) => (value === manual || items.includes(value) ? value : all));
        },
        (reason) => {
          if (!active) return;
          setRegion(manual);
          setRegionError(String(reason));
        },
      )
      .finally(() => {
        if (active) setLoadingRegions(false);
      });
    return () => {
      active = false;
    };
  }, [provider, account, version, roleSession, bootstrapRegion]);

  async function discover() {
    const id = ++current.current;
    setBusy(true);
    setError("");
    clearResults();
    try {
      const result = wholeProfile
        ? await ipc.kubeEksScan(account, bootstrapRegion)
        : {
            clusters:
              provider === "gke"
                ? await ipc.kubeCloudDiscover(provider, account, "", googleAccount)
                : await ipc.kubeCloudDiscover(provider, account, selectedRegion),
            failedRegions: [],
          };
      if (id === current.current) {
        setRows(result.clusters);
        setFailedRegions(result.failedRegions);
      }
    } catch (reason) {
      if (id === current.current) setError(String(reason));
    } finally {
      if (id === current.current) setBusy(false);
    }
  }

  async function connect(cluster: KubeCloudCluster) {
    setBusy(true);
    setMutating(true);
    onBusy(true);
    setError("");
    try {
      onConnected(await ipc.kubeCloudImport(cluster));
    } catch (reason) {
      setError(String(reason));
    } finally {
      setBusy(false);
      setMutating(false);
      onBusy(false);
    }
  }
  function configured(profile: string, mfa = false) {
    setAccount(profile);
    setRegion(all);
    setLocation("");
    clearResults();
    if (mfa) setRoleSession(profile);
    setSetup(undefined);
    reload((value) => value + 1);
  }
  if (setup === "sso")
    return (
      <KubernetesEksProfileSetup
        onClose={() => setSetup(undefined)}
        onBusy={onBusy}
        onConfigured={configured}
      />
    );
  if (setup === "role")
    return (
      <KubernetesEksRoleSetup
        profiles={accounts}
        initialSource={account}
        onClose={() => setSetup(undefined)}
        onBusy={onBusy}
        onConfigured={configured}
      />
    );
  if (setup === "access")
    return (
      <KubernetesEksAccessSetup
        profiles={accounts}
        onClose={() => setSetup(undefined)}
        onBusy={onBusy}
        onConfigured={(profile, region, accountId) => {
          configured(profile);
          setVerifiedAccess({ profile, region, account: accountId });
          try {
            localStorage.setItem(accessRegionKey(profile), region);
          } catch {
            /* Current session still retains the selected region. */
          }
          setRegion(manual);
          setLocation(region);
        }}
      />
    );
  return (
    <section
      aria-label={`连接 ${cloudNames[provider]}`}
      className="mx-auto w-full max-w-2xl space-y-3 p-4 text-xs"
    >
      <button
        type="button"
        className="toolbar-button -ml-2"
        disabled={mutating || signingIn}
        onClick={onClose}
      >
        <ArrowLeft size={14} aria-hidden="true" />
        返回添加集群
      </button>
      <h3
        ref={heading}
        tabIndex={-1}
        className="flex items-center gap-2 border-b border-edge pb-3 text-sm font-semibold outline-none"
      >
        <Cloud size={16} className="text-accent" />
        连接 {cloudNames[provider]}
      </h3>
      <div className="kube-cloud-fields">
        {provider === "gke" && (
          <Select
            aria-label="Google Cloud 账号"
            value={googleAccount}
            valueLabel={googleAccount ? undefined : "选择 Google Cloud 账号"}
            searchLabel="搜索 Google Cloud 账号"
            options={identities.map((value) => ({ value, label: value }))}
            disabled={mutating || signingIn || loadingIdentities}
            onValueChange={(value) => {
              current.current++;
              setGoogleAccount(value);
              setAccount("");
              setAccounts([]);
              clearResults();
            }}
          />
        )}
        <Select
          aria-label={provider === "eks" ? "AWS Profile" : "Google Cloud 项目"}
          value={account}
          options={accounts.map((value) => ({ value, label: value }))}
          valueLabel={account ? undefined : provider === "gke" ? "选择项目" : "AWS Profile"}
          disabled={busy || signingIn || loadingIdentities}
          searchLabel={provider === "gke" ? "搜索项目" : "搜索账号"}
          onValueChange={(value) => {
            setAccount(value);
            setRegion(all);
            setLocation("");
            clearResults();
          }}
        />
        {provider === "eks" && (
          <>
            <Select
              aria-label="AWS 区域"
              value={region}
              searchLabel="搜索区域"
              disabled={busy || signingIn || loadingRegions || !account}
              options={[
                ...(regions.length || region === all ? [{ value: all, label: "全部已启用区域" }] : []),
                ...regions.map((value) => ({ value, label: value })),
                { value: manual, label: "手动指定区域" },
              ]}
              onValueChange={(value) => {
                setRegion(value);
                clearResults();
              }}
            />
            {region === manual && (
              <input
                className="min-w-0 rounded border border-edge bg-raised px-2 py-1.5"
                placeholder="例如 ap-east-1"
                aria-label="手动输入 AWS 区域"
                value={location}
                onChange={(event) => {
                  setLocation(event.target.value);
                  clearResults();
                }}
                disabled={busy || signingIn || loadingRegions}
              />
            )}
          </>
        )}
        <button
          className="toolbar-button"
          aria-label="重新读取账号"
          disabled={busy || signingIn || loadingRegions || loadingIdentities}
          onClick={() => reload((value) => value + 1)}
        >
          <RefreshCw size={14} />
        </button>
        <button
          className="toolbar-button text-accent"
          disabled={!canDiscover}
          onClick={() => void discover()}
        >
          发现集群
        </button>
        {onTrack && (
          <button
            className="toolbar-button"
            disabled={!canDiscover}
            onClick={() =>
              onTrack(
                provider === "eks"
                  ? {
                      provider,
                      account,
                      region: wholeProfile ? undefined : selectedRegion,
                      ...(wholeProfile && bootstrapRegion ? { bootstrapRegion } : {}),
                    }
                  : { provider, project: account, googleAccount },
              )
            }
          >
            {provider === "eks" ? (wholeProfile ? "持续发现此 Profile" : "持续发现此区域") : "持续发现此项目"}
          </button>
        )}
      </div>
      <div className="flex flex-wrap items-start gap-2 border-t border-edge pt-3">
        {provider === "eks" && (
          <button
            type="button"
            className="toolbar-button border border-edge bg-raised"
            disabled={busy || signingIn}
            onClick={() => setSetup("sso")}
          >
            <Plus size={14} aria-hidden="true" />
            新建 AWS SSO Profile
          </button>
        )}
        {provider === "eks" && !!accounts.length && (
          <button
            type="button"
            className="toolbar-button border border-edge bg-raised"
            disabled={busy || signingIn}
            onClick={() => setSetup("role")}
          >
            <Plus size={14} aria-hidden="true" />
            新建 IAM 角色 Profile
          </button>
        )}
        {provider === "eks" && (
          <button
            type="button"
            className="toolbar-button border border-edge bg-raised"
            disabled={busy || signingIn}
            onClick={() => setSetup("access")}
          >
            <Plus size={14} aria-hidden="true" />
            新建访问密钥 Profile
          </button>
        )}
        {roleProfile ? (
          <button
            type="button"
            className="toolbar-button border border-edge bg-raised"
            disabled={busy || signingIn}
            onClick={() => setRoleSession(account)}
          >
            <Shield size={14} aria-hidden="true" />
            验证 IAM 角色会话
          </button>
        ) : (
          <KubernetesCloudLogin
            provider={provider}
            profile={provider === "eks" ? account : undefined}
            disabled={busy || loadingIdentities}
            onBusy={(value) => {
              setSigningIn(value);
              onBusy(value);
              if (value) {
                setError("");
                setRegionError("");
                setIdentityError("");
              }
            }}
            onAuthenticated={() => {
              if (provider === "eks" && region === manual && !location.trim()) setRegion(all);
              if (provider === "gke") {
                findNewIdentity.current = true;
                setLoadingIdentities(true);
              }
              reload((value) => value + 1);
            }}
          />
        )}
      </div>
      {busy && (
        <p role="status" className="text-weak">
          正在读取云集群信息…
        </p>
      )}
      {loadingIdentities && (
        <p role="status" className="text-weak">
          正在读取 Google Cloud 账号…
        </p>
      )}
      {provider === "gke" && <p className="text-weak">{t("kube.cloud.gkePlugin")}</p>}
      {loadingRegions && (
        <p role="status" className="text-weak">
          正在读取已启用的 AWS 区域…
        </p>
      )}
      {!!account && regionError && (region !== manual || !location.trim()) && (
        <p role="status" className="break-words text-warn">
          读取区域失败，可手动指定区域。{regionError}
        </p>
      )}
      {verifiedAccess?.profile === account && (
        <p role="status" className="text-weak">
          已验证 AWS 账号 {verifiedAccess.account}
        </p>
      )}
      {(identityError || error) && (
        <p role="alert" className="break-words text-danger">
          {identityError || error}
        </p>
      )}
      {!!failedRegions.length && (
        <p role="status" className="break-words text-warn">
          未能读取这些区域 · {failedRegions.join("、")}
        </p>
      )}
      {rows?.length === 0 && (
        <p className="text-weak">
          {failedRegions.length ? "已读取的区域没有集群。" : "当前账号和区域没有可接入的集群。"}
        </p>
      )}
      <ul className="divide-y divide-edge">
        {rows?.map((row) => (
          <li key={`${row.name}/${row.location}`} className="flex items-center gap-3 py-2">
            <div className="min-w-0 flex-1 break-all">
              <p>{row.name}</p>
              <p className="text-weak">
                {[row.location, row.account, row.googleAccount].filter(Boolean).join(" · ")}
              </p>
            </div>
            <button className="toolbar-button" disabled={busy || signingIn} onClick={() => void connect(row)}>
              <Plus size={14} />
              接入
            </button>
          </li>
        ))}
      </ul>
      {roleSession && (
        <KubernetesEksRoleSession
          profile={roleSession}
          onBusy={onBusy}
          onClose={() => setRoleSession(undefined)}
          onAuthenticated={() => {
            setRoleSession(undefined);
            if (region === manual && !location.trim()) setRegion(all);
            reload((value) => value + 1);
          }}
        />
      )}
    </section>
  );
}
