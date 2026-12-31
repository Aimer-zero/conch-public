import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useEffect, useRef, useState, type FormEvent } from "react";
import { Check, LoaderCircle, Search, Server, ShieldCheck, X } from "lucide-react";
import { useI18n } from "../../lib/i18n";
import {
  jumpServer,
  jumpServerError,
  type JumpServerChoice,
  type JumpServerConnection,
} from "../../lib/jumpServer";
import { useDialog } from "../../lib/useDialog";
import { Select } from "../Select";
import { HOST_FIELD_CLS, HOST_LABEL_TITLE_CLS } from "./hostFormDraft";

const savedGatewayKey = "conch.jumpserver.gateway.v1";

function lastGateway(): { gateway: string; fingerprint: string } | undefined {
  try {
    const saved = JSON.parse(localStorage.getItem(savedGatewayKey) ?? "null");
    if (typeof saved?.gateway === "string" && typeof saved.fingerprint === "string") return saved;
  } catch {
    // 本地偏好不可读时仍可临时登录。
  }
}

function rememberGateway(gateway: string, fingerprint: string, remember: boolean) {
  try {
    if (!remember) localStorage.removeItem(savedGatewayKey);
    else
      localStorage.setItem(
        savedGatewayKey,
        JSON.stringify({ gateway: new URL(gateway).origin, fingerprint }),
      );
  } catch {
    // 仅保存成功登录的站点和公开证书指纹，存储失败不影响连接。
  }
}

interface Props {
  onClose: () => void;
  onConnect: (connection: JumpServerConnection) => void;
}

export function JumpServerDialog({ onClose, onConnect }: Props) {
  const { t } = useI18n();
  const dialogRef = useDialog(onClose);
  const [saved] = useState(lastGateway);
  const [gateway, setGateway] = useState(saved?.gateway ?? "");
  const [fingerprint, setFingerprint] = useState(saved?.fingerprint ?? "");
  const [certificate, setCertificate] = useState("");
  const [checking, setChecking] = useState(false);
  const inspectVersion = useRef(0);
  const [username, setUsername] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [handle, setHandle] = useState("");
  const ownedHandle = useRef("");
  const pendingLogin = useRef<{ requestId: string; stop: UnlistenFn } | null>(null);
  const [waiting, setWaiting] = useState(false);
  const mounted = useRef(false);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      if (pendingLogin.current) {
        const { requestId, stop } = pendingLogin.current;
        pendingLogin.current = null;
        stop();
        void jumpServer.cancelLogin(requestId);
      }
      if (ownedHandle.current) void jumpServer.logout(ownedHandle.current);
    };
  }, []);

  async function inspectCertificate() {
    const version = ++inspectVersion.current;
    setChecking(true);
    setCertificate("");
    setError("");
    try {
      // 仅请求公开证书。检查时不携带任何账号信息，也不自动信任返回的指纹。
      const preview = await jumpServer.certificate(gateway.trim());
      if (version === inspectVersion.current) setCertificate(preview);
    } catch (e) {
      if (version === inspectVersion.current) setError(jumpServerError(e));
    } finally {
      if (version === inspectVersion.current) setChecking(false);
    }
  }

  const normalizedPin = (pin: string) => pin.replace(/[: ]/g, "").toUpperCase();
  const matches = !!certificate && normalizedPin(certificate) === normalizedPin(fingerprint);

  async function login(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy || checking) return;
    const form = event.currentTarget;
    const data = new FormData(form);
    const address = gateway.trim();
    const pin = fingerprint.trim();
    setBusy(true);
    setError("");
    try {
      const requestId = crypto.randomUUID();
      const stop = await listen<string>("jumpserver-approval", ({ payload }) => {
        if (payload === pendingLogin.current?.requestId) setWaiting(true);
      });
      if (!mounted.current) {
        stop();
        return;
      }
      pendingLogin.current = { requestId, stop };
      const result = jumpServer.login({
        requestId,
        gateway: address,
        fingerprint: pin,
        username: username.trim(),
        password: String(data.get("password") ?? ""),
        otp: String(data.get("otp") ?? "").trim(),
      });
      // 审批可能持续数分钟，发送给原生端后立即清空密码和动态验证码。
      data.delete("password");
      data.delete("otp");
      for (const field of form.querySelectorAll<HTMLInputElement>('input[type="password"]')) field.value = "";
      const loginHandle = await result;
      if (!mounted.current) {
        void jumpServer.logout(loginHandle);
        return;
      }
      ownedHandle.current = loginHandle;
      rememberGateway(address, pin, data.has("remember"));
      setHandle(loginHandle);
    } catch (e) {
      setError(jumpServerError(e));
    } finally {
      pendingLogin.current?.stop();
      pendingLogin.current = null;
      setWaiting(false);
      setBusy(false);
    }
  }

  function backToLogin() {
    if (ownedHandle.current) void jumpServer.logout(ownedHandle.current);
    ownedHandle.current = "";
    setHandle("");
  }

  return (
    <div
      ref={dialogRef}
      role="dialog"
      aria-label={t("jumpServer.entry")}
      aria-modal="true"
      tabIndex={-1}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-4 backdrop-blur-sm"
    >
      <div className="conch-glass-modal flex max-h-[90vh] w-[540px] max-w-[95vw] flex-col overflow-hidden rounded-xl text-sm">
        <header className="flex shrink-0 items-center gap-3 border-b border-edge px-5 py-4">
          <ShieldCheck size={18} className="shrink-0 text-neutral-300" aria-hidden />
          <div className="min-w-0">
            <h2 className="font-semibold text-neutral-100">{t("jumpServer.entry")}</h2>
            <p className="mt-0.5 truncate text-xs text-weak">
              {handle ? `${username} · ${gateway}` : t("jumpServer.loginHint")}
            </p>
          </div>
          <button
            type="button"
            aria-label={t("common.close")}
            tabIndex={-1}
            onClick={onClose}
            className="toolbar-button ml-auto shrink-0"
          >
            <X size={15} />
          </button>
        </header>
        {handle ? (
          <AssetPicker
            handle={handle}
            onBack={backToLogin}
            onConnect={(connection) => {
              // 句柄已交给终端，卸载弹窗时不能注销正在建立的会话。
              if (!ownedHandle.current) return;
              ownedHandle.current = "";
              onConnect(connection);
            }}
          />
        ) : (
          <form onSubmit={login} className="min-h-0 overflow-auto" autoComplete="off">
            <fieldset className="space-y-3 px-5 py-4" disabled={busy}>
              <label className="block">
                <span className={HOST_LABEL_TITLE_CLS}>{t("jumpServer.gateway")}</span>
                <input
                  type="url"
                  required
                  value={gateway}
                  onChange={(e) => {
                    inspectVersion.current++;
                    setChecking(false);
                    setError("");
                    setGateway(e.target.value);
                    setFingerprint("");
                    setCertificate("");
                  }}
                  spellCheck={false}
                  placeholder="https://jump.example.com:8443"
                  className={HOST_FIELD_CLS}
                />
              </label>
              <div className="grid grid-cols-2 gap-3">
                <label>
                  <span className={HOST_LABEL_TITLE_CLS}>{t("jumpServer.username")}</span>
                  <input
                    value={username}
                    required
                    spellCheck={false}
                    onChange={(e) => setUsername(e.target.value)}
                    className={HOST_FIELD_CLS}
                  />
                </label>
                <label>
                  <span className={HOST_LABEL_TITLE_CLS}>{t("jumpServer.password")}</span>
                  <input
                    key={gateway}
                    type="password"
                    name="password"
                    autoComplete="off"
                    required
                    className={HOST_FIELD_CLS}
                  />
                </label>
              </div>
              <label className="block">
                <span className={HOST_LABEL_TITLE_CLS}>{t("jumpServer.otp")}</span>
                <input
                  key={gateway}
                  name="otp"
                  type="password"
                  inputMode="numeric"
                  autoComplete="off"
                  className={HOST_FIELD_CLS}
                />
              </label>
              <label className="block">
                <span className={HOST_LABEL_TITLE_CLS}>{t("jumpServer.fingerprint")}</span>
                <input
                  value={fingerprint}
                  onChange={(e) => setFingerprint(e.target.value)}
                  spellCheck={false}
                  className={`${HOST_FIELD_CLS} font-mono`}
                />
              </label>
              <div className="flex items-center gap-3">
                <p className="flex-1 text-xs leading-5 text-weak">{t("jumpServer.pinHint")}</p>
                <button
                  type="button"
                  className="ui-btn ui-btn-sm shrink-0"
                  disabled={!gateway.trim() || checking}
                  onClick={() => void inspectCertificate()}
                >
                  {checking && <LoaderCircle size={13} className="animate-spin" />}
                  {t("jumpServer.inspect")}
                </button>
              </div>
              {certificate && (
                <section
                  aria-live="polite"
                  className="space-y-2 rounded-md border border-edge bg-bg p-3 text-xs"
                >
                  <p className="font-medium text-neutral-300">{t("jumpServer.preview")}</p>
                  <code className="block select-text break-words text-[11.5px] leading-5 text-neutral-200">
                    {certificate.slice(0, 48)}
                    <wbr />
                    {certificate.slice(48)}
                  </code>
                  {matches ? (
                    <p className="text-ok">{t("jumpServer.match")}</p>
                  ) : (
                    <>
                      {fingerprint.trim() && (
                        <p role="alert" className="text-warn">
                          {t("jumpServer.mismatch")}
                        </p>
                      )}
                      <button
                        type="button"
                        className="ui-btn ui-btn-sm"
                        onClick={() => setFingerprint(certificate)}
                      >
                        {t("jumpServer.useVerified")}
                      </button>
                    </>
                  )}
                </section>
              )}
              <label className="flex items-center gap-2 text-xs text-neutral-300">
                <input name="remember" type="checkbox" defaultChecked={!!saved} />
                {t("jumpServer.remember")}
              </label>
            </fieldset>
            <div className="space-y-2 px-5 pb-4 text-xs leading-5">
              {waiting ? (
                <p role="status" className="text-warn">
                  {t("jumpServer.waitApproval")}
                </p>
              ) : (
                <p className="text-weak">{t("jumpServer.authHint")}</p>
              )}
              {error && (
                <p role="alert" className="text-danger">
                  {error}
                </p>
              )}
            </div>
            <footer className="flex justify-end gap-2 border-t border-edge px-5 py-3">
              <button type="button" className="ui-btn" onClick={onClose}>
                {t("common.cancel")}
              </button>
              <button type="submit" className="ui-btn ui-btn-primary" disabled={busy || checking}>
                {busy && <LoaderCircle size={13} className="animate-spin" />}
                {t("jumpServer.login")}
              </button>
            </footer>
          </form>
        )}
      </div>
    </div>
  );
}

function AssetPicker({
  handle,
  onBack,
  onConnect,
}: Pick<Props, "onConnect"> & { handle: string; onBack: () => void }) {
  const { t } = useI18n();
  const [search, setSearch] = useState("");
  const [organizations, setOrganizations] = useState<JumpServerChoice[] | null>(null);
  const [orgId, setOrgId] = useState("");
  const [assets, setAssets] = useState<JumpServerChoice[]>([]);
  const [asset, setAsset] = useState<JumpServerChoice>();
  const [accounts, setAccounts] = useState<JumpServerChoice[]>([]);
  const [accountId, setAccountId] = useState("");
  const [busy, setBusy] = useState<"assets" | "accounts" | null>("assets");
  const [error, setError] = useState("");
  const request = useRef(0);
  const account = accounts.find((item) => item.id === accountId);

  async function loadChoices(selected?: JumpServerChoice, query = "", organization = orgId) {
    const current = ++request.current;
    setError("");
    setAsset(selected);
    setAccounts([]);
    setAccountId("");
    if (!selected) setAssets([]);
    setBusy(selected ? "accounts" : "assets");
    try {
      const choices = selected
        ? await jumpServer.accounts(handle, selected.id)
        : await jumpServer.assets(handle, query.trim(), organization);
      // 快速切换资产时忽略先前账号列表的迟到响应。
      if (current !== request.current) return;
      if (selected) {
        setAccounts(choices);
        if (choices.length === 1) setAccountId(choices[0].id);
      } else {
        setAssets(choices);
      }
    } catch (e) {
      if (current === request.current) setError(jumpServerError(e));
    } finally {
      if (current === request.current) setBusy(null);
    }
  }

  useEffect(() => {
    let active = true;
    void jumpServer
      .organizations(handle)
      .then((items) => {
        if (!active) return;
        const initialOrg = items[0]?.id ?? "";
        setOrganizations(items);
        setOrgId(initialOrg);
        void loadChoices(undefined, "", initialOrg);
      })
      .catch((error) => {
        if (!active) return;
        setError(jumpServerError(error));
        setBusy(null);
      });
    return () => {
      active = false;
      request.current++;
    };
  }, [handle]);

  return (
    <div className="min-h-0 overflow-auto">
      <section className="space-y-3 px-5 py-4">
        {organizations && organizations.length > 1 && (
          <div>
            <p className={`${HOST_LABEL_TITLE_CLS} mb-1`}>{t("jumpServer.organization")}</p>
            <Select
              aria-label={t("jumpServer.organization")}
              value={orgId}
              options={organizations.map((item) => ({ value: item.id, label: item.label }))}
              onValueChange={(id) => {
                setOrgId(id);
                setSearch("");
                void loadChoices(undefined, "", id);
              }}
              disabled={!!busy}
              className="w-full"
            />
          </div>
        )}
        <h3 className="text-xs font-semibold text-neutral-200">{t("jumpServer.asset")}</h3>
        <form
          className="flex items-center gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            if (organizations && !busy) void loadChoices(undefined, search);
          }}
        >
          <input
            type="search"
            className={`${HOST_FIELD_CLS} !mt-0`}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            aria-label={t("jumpServer.search")}
            placeholder={t("jumpServer.search")}
          />
          <button className="ui-btn shrink-0" disabled={!organizations || !!busy}>
            <Search size={14} aria-hidden />
            {t("common.search")}
          </button>
        </form>
        <div
          className="h-44 overflow-auto rounded-md border border-edge bg-bg p-1"
          aria-busy={busy === "assets"}
        >
          {assets.map((item) => (
            <button
              key={item.id}
              className="flex w-full items-center gap-2 rounded px-2 py-2 text-left text-xs text-neutral-300 hover:bg-panel aria-pressed:bg-raised aria-pressed:text-neutral-100"
              aria-pressed={asset?.id === item.id}
              disabled={!!busy}
              title={item.label}
              onClick={() => void loadChoices(item)}
            >
              <Server size={13} aria-hidden className="shrink-0 text-weak" />
              <span className="min-w-0 truncate">{item.label}</span>
              {asset?.id === item.id && <Check aria-hidden size={13} className="ml-auto shrink-0" />}
            </button>
          ))}
          {!assets.length && !error && (
            <p role="status" className="p-4 text-center text-xs text-weak">
              {t(busy ? "jumpServer.loading" : "jumpServer.noAssets")}
            </p>
          )}
        </div>
        <div>
          <p className={`${HOST_LABEL_TITLE_CLS} mb-1`}>{t("jumpServer.account")}</p>
          <Select
            aria-label={t("jumpServer.account")}
            value={accountId}
            valueLabel={busy === "accounts" ? t("jumpServer.loading") : undefined}
            options={accounts.map((item) => ({ value: item.id, label: item.label }))}
            onValueChange={setAccountId}
            className="w-full"
          />
          {asset && !error && !busy && !accounts.length && (
            <p role="status" className="mt-2 text-xs text-warn">
              {t("jumpServer.noAccounts")}
            </p>
          )}
        </div>
        {error && (
          <p role="alert" className="text-xs text-danger">
            {error}
          </p>
        )}
        <p className="text-xs text-weak">{t("jumpServer.noAccess")}</p>
      </section>
      <footer className="flex justify-between gap-2 border-t border-edge px-5 py-3">
        <button className="ui-btn" onClick={onBack}>
          {t("jumpServer.back")}
        </button>
        <button
          className="ui-btn ui-btn-primary"
          disabled={!asset || !account || !!busy}
          onClick={() => {
            if (asset && account) onConnect({ handle, asset, account });
          }}
        >
          {t("common.connect")}
        </button>
      </footer>
    </div>
  );
}
