import type { Dispatch, SetStateAction } from "react";
import { useI18n } from "../../lib/i18n";
import type { RdpOptions, VncOptions } from "../../lib/ultimateParityIpc";
import { Select } from "../Select";

interface Props {
  protocol: "vnc" | "rdp";
  isEditing: boolean;
  username: string;
  setUsername: (v: string) => void;
  password: string;
  setPassword: (v: string) => void;
  vncOptions: VncOptions;
  setVncOptions: Dispatch<SetStateAction<VncOptions>>;
  rdpOptions: RdpOptions;
  setRdpOptions: Dispatch<SetStateAction<RdpOptions>>;
  fieldCls: string;
  labelTitleCls: string;
}

export function HostRemoteDesktopFields({
  protocol,
  isEditing,
  username,
  setUsername,
  password,
  setPassword,
  vncOptions,
  setVncOptions,
  rdpOptions,
  setRdpOptions,
  fieldCls,
  labelTitleCls,
}: Props) {
  const { t } = useI18n();

  if (protocol === "vnc") {
    return (
      <div className="space-y-3 rounded-lg border border-edge bg-bg/60 p-3 text-xs">
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <label className="block">
            <span className={labelTitleCls}>{t("remote.vncPasswordLabel")}</span>
            <input
              type="password"
              className={fieldCls}
              value={password}
              placeholder={isEditing ? t("hosts.leaveBlankToKeepCurrent") : ""}
              onChange={(e) => setPassword(e.target.value)}
            />
          </label>
          <label className="block">
            <span className={labelTitleCls}>{t("remote.vncScaling")}</span>
            <Select
              aria-label={t("remote.vncScaling")}
              className="mt-1 w-full"
              value={vncOptions.scalingMode ?? "fit"}
              options={[
                { value: "fit", label: t("remote.vncFit") },
                { value: "actual", label: t("remote.vncActual") },
              ]}
              onValueChange={(v) =>
                setVncOptions((p) => ({ ...p, scalingMode: v === "actual" ? "actual" : "fit" }))
              }
            />
          </label>
        </div>
        <div className="grid grid-cols-2 gap-2 text-[11px]">
          <label className="flex cursor-pointer items-center gap-2 text-neutral-200">
            <input
              type="checkbox"
              checked={Boolean(vncOptions.viewOnly)}
              onChange={(e) => setVncOptions((p) => ({ ...p, viewOnly: e.target.checked }))}
            />
            {t("remote.vncViewOnly")}
          </label>
          <label className="flex cursor-pointer items-center gap-2 text-neutral-200">
            <input
              type="checkbox"
              checked={vncOptions.shared !== false}
              onChange={(e) => setVncOptions((p) => ({ ...p, shared: e.target.checked }))}
            />
            {t("remote.vncShared")}
          </label>
        </div>
      </div>
    );
  }

  return (
    <div className="space-y-3 rounded-lg border border-edge bg-bg/60 p-3 text-xs">
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <label className="block">
          <span className={labelTitleCls}>{t("hosts.username")}</span>
          <input
            className={`${fieldCls} font-mono`}
            value={username}
            autoCapitalize="none"
            spellCheck={false}
            onChange={(e) => setUsername(e.target.value)}
          />
        </label>
        <label className="block">
          <span className={labelTitleCls}>{t("common.password")}</span>
          <input
            type="password"
            className={fieldCls}
            value={password}
            placeholder={isEditing ? t("hosts.leaveBlankToKeepCurrent") : ""}
            onChange={(e) => setPassword(e.target.value)}
          />
        </label>
      </div>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
        <label className="block">
          <span className={labelTitleCls}>{t("remote.rdpDomain")}</span>
          <input
            className={`${fieldCls} font-mono`}
            value={rdpOptions.domain ?? ""}
            onChange={(e) => setRdpOptions((p) => ({ ...p, domain: e.target.value }))}
          />
        </label>
        <label className="block">
          <span className={labelTitleCls}>{t("remote.rdpResolution")} (W)</span>
          <input
            type="number"
            className={`${fieldCls} font-mono`}
            value={rdpOptions.width ?? 1440}
            onChange={(e) => setRdpOptions((p) => ({ ...p, width: Number(e.target.value) || 1440 }))}
          />
        </label>
        <label className="block">
          <span className={labelTitleCls}>{t("remote.rdpResolution")} (H)</span>
          <input
            type="number"
            className={`${fieldCls} font-mono`}
            value={rdpOptions.height ?? 900}
            onChange={(e) => setRdpOptions((p) => ({ ...p, height: Number(e.target.value) || 900 }))}
          />
        </label>
      </div>
      <div className="grid grid-cols-2 gap-2 text-[11px] sm:grid-cols-3">
        <label className="flex cursor-pointer items-center gap-2 text-neutral-200">
          <input
            type="checkbox"
            checked={Boolean(rdpOptions.fullscreen)}
            onChange={(e) => setRdpOptions((p) => ({ ...p, fullscreen: e.target.checked }))}
          />
          {t("remote.rdpFullscreen")}
        </label>
        <label className="flex cursor-pointer items-center gap-2 text-neutral-200">
          <input
            type="checkbox"
            checked={rdpOptions.dynamicResize !== false}
            onChange={(e) => setRdpOptions((p) => ({ ...p, dynamicResize: e.target.checked }))}
          />
          {t("remote.rdpDynamicResize")}
        </label>
        <label className="flex cursor-pointer items-center gap-2 text-neutral-200">
          <input
            type="checkbox"
            checked={rdpOptions.ignoreCert !== false}
            onChange={(e) => setRdpOptions((p) => ({ ...p, ignoreCert: e.target.checked }))}
          />
          {t("remote.rdpIgnoreCert")}
        </label>
        <label className="flex cursor-pointer items-center gap-2 text-neutral-200">
          <input
            type="checkbox"
            checked={rdpOptions.clipboard !== false}
            onChange={(e) => setRdpOptions((p) => ({ ...p, clipboard: e.target.checked }))}
          />
          {t("remote.rdpClipboard")}
        </label>
        <label className="flex cursor-pointer items-center gap-2 text-neutral-200">
          <input
            type="checkbox"
            checked={Boolean(rdpOptions.audio)}
            onChange={(e) => setRdpOptions((p) => ({ ...p, audio: e.target.checked }))}
          />
          {t("remote.rdpAudio")}
        </label>
      </div>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <label className="block">
          <span className={labelTitleCls}>{t("remote.rdpSharedFolder")}</span>
          <input
            className={`${fieldCls} font-mono`}
            value={rdpOptions.sharedFolder ?? ""}
            placeholder="/Users/me/share"
            onChange={(e) => setRdpOptions((p) => ({ ...p, sharedFolder: e.target.value }))}
          />
        </label>
        <label className="block">
          <span className={labelTitleCls}>{t("remote.rdpGateway")}</span>
          <input
            className={`${fieldCls} font-mono`}
            value={rdpOptions.gateway ?? ""}
            placeholder="rdgw.example.com"
            onChange={(e) => setRdpOptions((p) => ({ ...p, gateway: e.target.value }))}
          />
        </label>
      </div>
    </div>
  );
}
