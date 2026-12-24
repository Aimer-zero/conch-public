import { useState } from "react";
import { Bot, Play, Shield } from "lucide-react";
import { askAi } from "../../lib/agent/askAi";
import {
  devOpsIpc,
  type PortProbeResult,
  type RemoteFirewallSummary,
  type RemoteTraceResult,
} from "../../lib/devOpsIpc";
import { useI18n } from "../../lib/i18n";

interface Props {
  sid: string;
  hostLabel: string;
  connected: boolean;
}

export function RemoteNetDiagPanel({ sid, hostLabel, connected }: Props) {
  const { t } = useI18n();
  const [targetsRaw, setTargetsRaw] = useState("127.0.0.1:22\n127.0.0.1:80");
  const [matrix, setMatrix] = useState<PortProbeResult[]>([]);
  const [traceTarget, setTraceTarget] = useState("1.1.1.1");
  const [traceRes, setTraceRes] = useState<RemoteTraceResult | null>(null);
  const [firewall, setFirewall] = useState<RemoteFirewallSummary | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  async function runMatrix() {
    setBusy(true);
    setError("");
    try {
      const list = targetsRaw
        .split(/\r?\n/)
        .map((s) => s.trim())
        .filter(Boolean);
      setMatrix(await devOpsIpc.remoteNetPortMatrix(sid, list));
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function runTrace() {
    if (!traceTarget.trim()) return;
    setBusy(true);
    setError("");
    try {
      setTraceRes(await devOpsIpc.remoteNetTraceDns(sid, traceTarget.trim()));
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  async function loadFirewall() {
    setBusy(true);
    setError("");
    try {
      setFirewall(await devOpsIpc.remoteNetFirewallInspect(sid));
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }

  function handleAskAi() {
    askAi({
      prompt: `请基于主机「${hostLabel}」视角下的内网端口矩阵、MTR/DNS 诊断与防火墙规则，分析连通性阻塞点：`,
      selection: JSON.stringify({ matrix, traceRes, firewall }, null, 2).slice(0, 5000),
      sessionId: sid,
    });
  }

  return (
    <div className="space-y-4 text-xs">
      <div className="flex items-center justify-between">
        <span className="font-medium text-neutral-100">{t("netDiag.remoteTab")}</span>
        <button type="button" onClick={handleAskAi} className="toolbar-button text-[11px]">
          <Bot size={11} />
          {t("httpWb.askAi")}
        </button>
      </div>

      {error && (
        <div className="rounded border border-danger/30 bg-danger/10 px-2.5 py-1.5 text-danger">{error}</div>
      )}

      {/* 1. Port Reachability Matrix */}
      <div className="ui-card space-y-2 p-3">
        <div className="flex items-center justify-between">
          <span className="font-medium text-neutral-100">{t("netDiag.portMatrix")}</span>
          <button
            type="button"
            disabled={!connected || busy}
            onClick={() => void runMatrix()}
            className="ui-btn ui-btn-primary ui-btn-sm"
          >
            <Play size={10} aria-hidden="true" />
            {t("netDiag.runMatrix")}
          </button>
        </div>
        <textarea
          value={targetsRaw}
          onChange={(e) => setTargetsRaw(e.target.value)}
          rows={3}
          placeholder={t("netDiag.targetsPlaceholder")}
          className="ui-input w-full p-2 font-mono text-[11px]"
        />
        {matrix.length > 0 && (
          <div className="space-y-1 font-mono text-[11px] tabular-nums">
            {matrix.map((m) => (
              <div
                key={m.target}
                className="flex items-center justify-between rounded border border-edge/60 bg-bg px-2.5 py-1"
              >
                <span className="text-neutral-200">{m.target}</span>
                <span className={m.reachable ? "text-ok" : "text-danger"}>
                  {m.reachable ? `OPEN · ${m.latencyMs}ms` : `CLOSED · ${m.detail}`}
                </span>
              </div>
            ))}
          </div>
        )}
      </div>

      {/* 2. MTR / DNS Trace */}
      <div className="ui-card space-y-2 p-3">
        <span className="font-medium text-neutral-100">{t("netDiag.mtrDns")}</span>
        <div className="flex items-center gap-2">
          <input
            value={traceTarget}
            onChange={(e) => setTraceTarget(e.target.value)}
            placeholder="api.internal or 10.0.0.1"
            className="ui-input flex-1 px-2.5 py-1 font-mono text-[11px]"
          />
          <button
            type="button"
            disabled={!connected || busy}
            onClick={() => void runTrace()}
            className="ui-btn ui-btn-secondary ui-btn-sm"
          >
            {t("httpWb.send")}
          </button>
        </div>
        {traceRes && (
          <div className="space-y-1 font-mono text-[11px]">
            {traceRes.dnsRecords.length > 0 && (
              <div className="text-neutral-300">DNS: {traceRes.dnsRecords.join(", ")}</div>
            )}
            <pre className="max-h-40 overflow-auto rounded border border-edge bg-bg p-2 text-[10px] text-neutral-200">
              {traceRes.traceOutput || "(empty)"}
            </pre>
          </div>
        )}
      </div>

      {/* 3. Read-Only Firewall Inspector */}
      <div className="ui-card space-y-2 p-3">
        <div className="flex items-center justify-between">
          <span className="flex items-center gap-1.5 font-medium text-neutral-100">
            <Shield size={12} aria-hidden="true" />
            {t("netDiag.firewall")}
          </span>
          <button
            type="button"
            disabled={!connected || busy}
            onClick={() => void loadFirewall()}
            className="rounded border border-edge bg-raised px-2.5 py-1 text-[11px] text-neutral-100 disabled:opacity-40"
          >
            {t("netDiag.loadFirewall")}
          </button>
        </div>
        {firewall && (
          <div className="space-y-1.5">
            <div className="font-mono text-[10px] text-weak">
              engine: <span className="text-neutral-200">{firewall.engine}</span> · status:{" "}
              <span className="text-neutral-200">{firewall.status}</span> · {firewall.rules.length} rules
            </div>
            {firewall.rules.length > 0 ? (
              <div className="max-h-48 overflow-auto font-mono text-[10px]">
                {firewall.rules.slice(0, 60).map((r, i) => (
                  <div
                    key={i}
                    className="flex items-center gap-2 border-t border-edge/50 py-1 text-neutral-200"
                  >
                    <span className="w-16 shrink-0 text-weak">{r.chain}</span>
                    <span
                      className={`w-16 shrink-0 ${
                        r.action.includes("DROP") || r.action.includes("DENY") || r.action.includes("REJECT")
                          ? "text-danger"
                          : "text-ok"
                      }`}
                    >
                      {r.action}
                    </span>
                    <span className="w-14 shrink-0 text-neutral-300">{r.protocol}</span>
                    <span className="truncate text-neutral-200">{r.ports}</span>
                    <span className="ml-auto text-weak">{r.source}</span>
                  </div>
                ))}
              </div>
            ) : (
              <pre className="max-h-32 overflow-auto rounded border border-edge bg-bg p-2 font-mono text-[10px] text-weak">
                {firewall.rawOutput}
              </pre>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
