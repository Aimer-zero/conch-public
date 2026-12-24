import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import { ArrowLeft, Shield } from "lucide-react";
import { ipc } from "../../lib/ipc";
import { Select } from "../Select";

const inputClass = "w-full rounded border border-edge bg-raised px-2 py-1.5";
const awsProfile = /^[a-z0-9][a-z0-9_.-]{0,127}$/i;

export function KubernetesEksRoleSetup({
  profiles,
  initialSource,
  onClose,
  onConfigured,
  onBusy,
}: {
  profiles: string[];
  initialSource: string;
  onClose: () => void;
  onConfigured: (profile: string, mfa: boolean) => void;
  onBusy: (busy: boolean) => void;
}) {
  const id = useId();
  const [name, setName] = useState("");
  const [source, setSource] = useState(initialSource);
  const [arn, setArn] = useState("");
  const [region, setRegion] = useState("");
  const [external, setExternal] = useState("");
  const [session, setSession] = useState("");
  const [mfa, setMfa] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const mounted = useRef(false);
  const profile = name.trim();
  const duplicate = profiles.includes(profile);
  const roleArn = arn.trim();
  const partition = roleArn.split(":")[1];
  const defaultRegion =
    partition === "aws"
      ? "us-east-1"
      : partition === "aws-cn"
        ? "cn-north-1"
        : partition === "aws-us-gov"
          ? "us-gov-west-1"
          : "";
  const effectiveRegion = region.trim() || defaultRegion;
  const canSave =
    awsProfile.test(profile) &&
    !duplicate &&
    !!source &&
    /^arn:aws[a-z0-9-]*:iam::\d{12}:role\/.+/.test(roleArn) &&
    /^[a-z][a-z0-9-]*$/.test(effectiveRegion);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!canSave || busy) return;
    setBusy(true);
    onBusy(true);
    setError("");
    try {
      const mfaSerial = mfa.trim();
      await ipc.kubeEksCreateRole({
        profile,
        sourceProfile: source,
        roleArn,
        region: effectiveRegion,
        externalId: external.trim() || undefined,
        sessionName: session.trim() || undefined,
        ...(mfaSerial ? { mfaSerial } : {}),
      });
      if (mounted.current) onConfigured(profile, !!mfaSerial);
    } catch (reason) {
      if (mounted.current) setError(String(reason));
    } finally {
      if (mounted.current) setBusy(false);
      onBusy(false);
    }
  }

  return (
    <section
      aria-label="新建 AWS IAM 角色 Profile"
      className="mx-auto w-full max-w-3xl space-y-3 px-5 py-8 text-xs sm:px-8"
    >
      <button type="button" className="toolbar-button -ml-2 mb-1" disabled={busy} onClick={onClose}>
        <ArrowLeft size={14} aria-hidden="true" />
        返回 AWS EKS
      </button>
      <h3 className="flex items-center gap-2 text-lg font-semibold">
        <Shield size={19} className="text-accent" aria-hidden="true" />
        新建 AWS IAM 角色 Profile
      </h3>
      <form className="max-w-xl space-y-3" onSubmit={(event) => void save(event)}>
        <div className="grid gap-3 sm:grid-cols-2">
          <label htmlFor={id + "-profile"} className="space-y-1.5 text-weak">
            <span className="block">Profile 名称</span>
            <input
              id={id + "-profile"}
              className={inputClass}
              value={name}
              onChange={(event) => setName(event.target.value)}
              placeholder="例如 platform-readonly"
              autoComplete="off"
              spellCheck={false}
              aria-invalid={!!profile && (duplicate || !awsProfile.test(profile))}
              autoFocus
              disabled={busy}
            />
          </label>
          <div className="space-y-1.5 text-weak">
            <span className="block" aria-hidden="true">
              来源 AWS Profile
            </span>
            <Select
              aria-label="来源 AWS Profile"
              className="w-full"
              value={source}
              options={profiles.map((value) => ({ value, label: value }))}
              onValueChange={setSource}
              searchLabel="搜索来源 Profile"
              disabled={busy}
            />
          </div>
        </div>
        {duplicate && (
          <p role="status" className="text-warn">
            此 Profile 已存在。请输入一个新名称。
          </p>
        )}
        <label htmlFor={id + "-arn"} className="block space-y-1.5 text-weak">
          <span className="block">IAM 角色 ARN</span>
          <input
            id={id + "-arn"}
            className={inputClass}
            value={arn}
            onChange={(event) => setArn(event.target.value)}
            placeholder="arn:aws:iam::123456789012:role/ClusterOperator"
            autoComplete="off"
            spellCheck={false}
            disabled={busy}
          />
        </label>
        <div className="grid gap-3 sm:grid-cols-2">
          <label htmlFor={id + "-region"} className="space-y-1.5 text-weak">
            <span className="block">AWS 区域</span>
            <input
              id={id + "-region"}
              className={inputClass}
              value={region}
              onChange={(event) => setRegion(event.target.value)}
              placeholder={defaultRegion ? `默认 ${defaultRegion}` : "例如 us-west-2"}
              autoComplete="off"
              spellCheck={false}
              disabled={busy}
            />
          </label>
          <label htmlFor={id + "-session"} className="space-y-1.5 text-weak">
            <span className="block">会话名称（可选）</span>
            <input
              id={id + "-session"}
              className={inputClass}
              value={session}
              onChange={(event) => setSession(event.target.value)}
              placeholder="例如 conch-oncall"
              autoComplete="off"
              spellCheck={false}
              disabled={busy}
            />
          </label>
        </div>
        <div className="grid gap-3 sm:grid-cols-2">
          <label htmlFor={id + "-external"} className="space-y-1.5 text-weak">
            <span className="block">External ID（可选）</span>
            <input
              id={id + "-external"}
              className={inputClass}
              value={external}
              onChange={(event) => setExternal(event.target.value)}
              placeholder="角色信任策略要求时填写"
              autoComplete="off"
              spellCheck={false}
              disabled={busy}
            />
          </label>
          <label htmlFor={id + "-mfa"} className="space-y-1.5 text-weak">
            <span className="block">MFA 设备 ARN 或序列号（可选）</span>
            <input
              id={id + "-mfa"}
              className={inputClass}
              value={mfa}
              onChange={(event) => setMfa(event.target.value)}
              placeholder="例如 arn:aws:iam::123456789012:mfa/ops"
              autoComplete="off"
              spellCheck={false}
              disabled={busy}
            />
          </label>
        </div>
        <p className="text-weak">
          保存到本机 AWS CLI 配置。发现集群时，AWS CLI 会用来源 Profile 取得角色凭据。
        </p>
        <button
          type="submit"
          className="toolbar-button border border-edge bg-raised"
          disabled={!canSave || busy}
        >
          {busy ? "正在保存…" : "保存角色 Profile"}
        </button>
        {error && (
          <p role="alert" className="break-words text-danger">
            {error}
          </p>
        )}
      </form>
    </section>
  );
}
