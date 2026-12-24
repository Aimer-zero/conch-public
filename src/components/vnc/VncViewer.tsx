import { useCallback, useEffect, useRef, useState } from "react";
import {
  Activity,
  Camera,
  Clipboard,
  Eye,
  EyeOff,
  Keyboard,
  Lock,
  Maximize2,
  Minimize2,
  Monitor,
  RefreshCw,
  X,
} from "lucide-react";
import { useI18n } from "../../lib/i18n";
import type { Host } from "../../lib/types";
import { ultimateParityIpc, type VncSessionInfo } from "../../lib/ultimateParityIpc";
import {
  ByteQueue,
  decodeLatin1,
  encodeLatin1,
  keyEventToX11Keysym,
  parseVncOptions,
  rfbDesEncryptChallenge,
  RfbSessionDecoder,
} from "../../lib/vnc/rfbProtocol";
import { useToastStore } from "../../stores/toast";
import { SessionDiagnosticsDialog } from "../terminal/SessionDiagnosticsDialog";

export { rfbDesEncryptChallenge };

interface Props {
  host: Host;
  onClose: () => void;
}

export function VncViewer({ host, onClose }: Props) {
  const { t } = useI18n();
  const tRef = useRef(t);
  tRef.current = t;
  const pushToast = useToastStore((s) => s.push);

  const initialOpts = parseVncOptions(host.vnc_options);
  const wrapperRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const wsRef = useRef<WebSocket | null>(null);
  const sessionRef = useRef<VncSessionInfo | null>(null);
  const buttonMaskRef = useRef(0);
  const pendingChallengeRef = useRef<Uint8Array | null>(null);

  const [status, setStatus] = useState<"connecting" | "auth" | "connected" | "disconnected" | "error">(
    "connecting",
  );
  const [statusText, setStatusText] = useState(() => t("remote.vncConnecting"));
  const [desktopSize, setDesktopSize] = useState<{ w: number; h: number }>({ w: 1024, h: 768 });
  const [desktopName, setDesktopName] = useState(host.alias);
  const [fitMode, setFitMode] = useState(initialOpts.scalingMode === "fit");
  const [viewOnly, setViewOnly] = useState(initialOpts.viewOnly);
  const [diagOpen, setDiagOpen] = useState(false);
  const [reconnectTick, setReconnectTick] = useState(0);
  const [promptPassword, setPromptPassword] = useState("");
  const [activeEncoding, setActiveEncoding] = useState("");

  const sendRaw = useCallback((bytes: Uint8Array) => {
    const ws = wsRef.current;
    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(bytes.slice().buffer);
    }
  }, []);

  const sendFramebufferUpdateRequest = useCallback(
    (incremental: boolean, w: number, h: number) => {
      const pkt = new Uint8Array(10);
      const dv = new DataView(pkt.buffer);
      pkt[0] = 3; // FramebufferUpdateRequest
      pkt[1] = incremental ? 1 : 0;
      dv.setUint16(2, 0);
      dv.setUint16(4, 0);
      dv.setUint16(6, w);
      dv.setUint16(8, h);
      sendRaw(pkt);
    },
    [sendRaw],
  );

  const sendKeyEvent = useCallback(
    (keysym: number, down: boolean) => {
      if (viewOnly) return;
      const pkt = new Uint8Array(8);
      const dv = new DataView(pkt.buffer);
      pkt[0] = 4; // KeyEvent
      pkt[1] = down ? 1 : 0;
      dv.setUint32(4, keysym >>> 0);
      sendRaw(pkt);
    },
    [sendRaw, viewOnly],
  );

  const sendPointerEvent = useCallback(
    (x: number, y: number, mask: number) => {
      if (viewOnly) return;
      const pkt = new Uint8Array(6);
      const dv = new DataView(pkt.buffer);
      pkt[0] = 5; // PointerEvent
      pkt[1] = mask & 0xff;
      dv.setUint16(2, Math.max(0, Math.min(65535, Math.round(x))));
      dv.setUint16(4, Math.max(0, Math.min(65535, Math.round(y))));
      sendRaw(pkt);
    },
    [sendRaw, viewOnly],
  );

  const submitPromptPassword = useCallback(() => {
    const chal = pendingChallengeRef.current;
    if (!chal) return;
    pendingChallengeRef.current = null;
    sendRaw(rfbDesEncryptChallenge(chal, promptPassword));
    setPromptPassword("");
    setStatus("connecting");
    setStatusText(tRef.current("remote.vncConnecting"));
  }, [promptPassword, sendRaw]);

  useEffect(() => {
    let alive = true;
    const queue = new ByteQueue();
    const fbDecoder = new RfbSessionDecoder();
    const parsedOpts = parseVncOptions(host.vnc_options);
    const sharedByte = parsedOpts.shared ? 1 : 0;
    const jpegQuality = Math.max(0, Math.min(9, parsedOpts.quality));
    let phase: "version" | "sec_types" | "vnc_challenge" | "sec_result" | "server_init" | "normal" =
      "version";
    let rfbMinor = 8;
    let fbWidth = 1024;
    let fbHeight = 768;
    let password = "";

    const start = async () => {
      setStatus("connecting");
      setStatusText(tRef.current("remote.vncConnecting"));
      pendingChallengeRef.current = null;
      try {
        const info = await ultimateParityIpc.vncSessionCreate(host.id);
        if (!alive) {
          void ultimateParityIpc.vncSessionClose(info.sessionId);
          return;
        }
        sessionRef.current = info;
        password = info.password;

        const ws = new WebSocket(info.wsUrl);
        ws.binaryType = "arraybuffer";
        wsRef.current = ws;

        const processQueue = () => {
          const canvas = canvasRef.current;
          const ctx = canvas?.getContext("2d") ?? null;
          let progressed = true;
          while (progressed && alive) {
            progressed = false;
            if (phase === "version") {
              const ver = queue.consume(12);
              if (!ver) return;
              const str = new TextDecoder().decode(ver);
              rfbMinor = str.includes("003.008") ? 8 : str.includes("003.007") ? 7 : 3;
              ws.send(new TextEncoder().encode(`RFB 003.00${rfbMinor}\n`));
              phase = "sec_types";
              progressed = true;
            } else if (phase === "sec_types") {
              if (rfbMinor === 3) {
                const sec = queue.consume(4);
                if (!sec) return;
                const st = new DataView(sec.buffer).getUint32(0);
                if (st === 1) {
                  ws.send(new Uint8Array([sharedByte]));
                  phase = "server_init";
                } else if (st === 2) {
                  phase = "vnc_challenge";
                } else {
                  setStatus("error");
                  setStatusText(`Unsupported VNC security type ${st}`);
                  ws.close();
                  return;
                }
                progressed = true;
              } else {
                const view = queue.view();
                if (view.length < 1) return;
                const n = view[0];
                if (n === 0) {
                  setStatus("error");
                  setStatusText("VNC server rejected connection");
                  ws.close();
                  return;
                }
                const header = queue.consume(1 + n);
                if (!header) return;
                const types = Array.from(header.subarray(1));
                if (types.includes(1)) {
                  ws.send(new Uint8Array([1]));
                  phase = rfbMinor >= 8 ? "sec_result" : "server_init";
                  if (rfbMinor < 8) ws.send(new Uint8Array([sharedByte]));
                } else if (types.includes(2)) {
                  ws.send(new Uint8Array([2]));
                  phase = "vnc_challenge";
                } else {
                  setStatus("error");
                  setStatusText(`Unsupported VNC security types: ${types.join(",")}`);
                  ws.close();
                  return;
                }
                progressed = true;
              }
            } else if (phase === "vnc_challenge") {
              const chal = queue.consume(16);
              if (!chal) return;
              phase = "sec_result";
              if (!password) {
                pendingChallengeRef.current = chal;
                setStatus("auth");
                setStatusText("VNC authentication required");
                return;
              }
              ws.send(rfbDesEncryptChallenge(chal, password).slice().buffer);
              progressed = true;
            } else if (phase === "sec_result") {
              const res = queue.consume(4);
              if (!res) return;
              const code = new DataView(res.buffer).getUint32(0);
              if (code !== 0) {
                setStatus("error");
                setStatusText("VNC authentication failed");
                ws.close();
                return;
              }
              ws.send(new Uint8Array([sharedByte])); // ClientInit
              phase = "server_init";
              progressed = true;
            } else if (phase === "server_init") {
              const view = queue.view();
              if (view.length < 24) return;
              const dv = new DataView(view.buffer, view.byteOffset, 24);
              const nameLen = dv.getUint32(20);
              if (view.length < 24 + nameLen) return;
              const initBuf = queue.consume(24 + nameLen);
              if (!initBuf) return;
              const idv = new DataView(initBuf.buffer);
              fbWidth = idv.getUint16(0) || 1024;
              fbHeight = idv.getUint16(2) || 768;
              const name = new TextDecoder().decode(initBuf.subarray(24)).trim();
              if (name) setDesktopName(name);
              setDesktopSize({ w: fbWidth, h: fbHeight });
              if (canvas) {
                canvas.width = fbWidth;
                canvas.height = fbHeight;
              }

              // SetPixelFormat: 32bpp, depth 24, little-endian, true-color, R@16 G@8 B@0
              const spf = new Uint8Array(20);
              const spfDv = new DataView(spf.buffer);
              spf[0] = 0;
              spf[4] = 32;
              spf[5] = 24;
              spf[6] = 0;
              spf[7] = 1;
              spfDv.setUint16(8, 255);
              spfDv.setUint16(10, 255);
              spfDv.setUint16(12, 255);
              spf[14] = 16;
              spf[15] = 8;
              spf[16] = 0;
              ws.send(spf);

              // SetEncodings: Tight (7), ZRLE (16), Zlib (6), Hextile (5), CopyRect (1), RRE (2), Raw (0),
              // DesktopSize (-223), LastRect (-224), Cursor (-239), CompressionLevel 6 (-250), JPEG Quality (-32 + q)
              const encs = [7, 16, 6, 5, 1, 2, 0, -223, -224, -239, -250, -32 + jpegQuality];
              const se = new Uint8Array(4 + encs.length * 4);
              const seDv = new DataView(se.buffer);
              se[0] = 2;
              seDv.setUint16(2, encs.length);
              encs.forEach((e, idx) => seDv.setInt32(4 + idx * 4, e));
              ws.send(se);

              phase = "normal";
              setStatus("connected");
              setStatusText(tRef.current("remote.vncConnected"));
              sendFramebufferUpdateRequest(false, fbWidth, fbHeight);
              progressed = true;
            } else {
              if (fbDecoder.inFrame || queue.view()[0] === 0) {
                if (!fbDecoder.inFrame && queue.length < 1) return;
                const decoded = fbDecoder.processFromQueue(queue, ctx, canvas);
                if (fbDecoder.activeEncoding) setActiveEncoding(fbDecoder.activeEncoding);
                if (decoded.status === "error") {
                  setStatus("error");
                  setStatusText(decoded.message);
                  ws.close();
                  return;
                }
                if (decoded.newSize) {
                  fbWidth = decoded.newSize.w;
                  fbHeight = decoded.newSize.h;
                  setDesktopSize(decoded.newSize);
                }
                if (decoded.status === "need_more") return;
                sendFramebufferUpdateRequest(true, fbWidth, fbHeight);
                progressed = true;
                continue;
              }
              const view = queue.view();
              if (view.length < 1) return;
              const msgType = view[0];
              if (msgType === 1) {
                // SetColourMapEntries
                if (view.length < 6) return;
                const dv = new DataView(view.buffer, view.byteOffset, 6);
                const nColors = dv.getUint16(4);
                const total = 6 + nColors * 6;
                if (view.length < total) return;
                queue.discard(total);
                progressed = true;
              } else if (msgType === 2) {
                // Bell
                queue.discard(1);
                progressed = true;
              } else if (msgType === 3) {
                // ServerCutText (RFC 6143 ISO-8859-1)
                if (view.length < 8) return;
                const dv = new DataView(view.buffer, view.byteOffset, 8);
                const len = dv.getUint32(4);
                if (view.length < 8 + len) return;
                const cut = queue.consume(8 + len);
                if (cut) {
                  const text = decodeLatin1(cut.subarray(8));
                  void navigator.clipboard?.writeText(text).catch(() => {});
                }
                progressed = true;
              } else {
                setStatus("error");
                setStatusText(`Unsupported RFB server message type ${msgType}`);
                ws.close();
                return;
              }
            }
          }
        };

        ws.onmessage = (ev) => {
          if (ev.data instanceof ArrayBuffer) {
            queue.push(new Uint8Array(ev.data));
            processQueue();
          }
        };
        ws.onerror = () => {
          if (!alive) return;
          setStatus("error");
          setStatusText("VNC WebSocket bridge error");
        };
        ws.onclose = () => {
          if (!alive) return;
          setStatus((cur) => (cur === "error" ? cur : "disconnected"));
          setStatusText((cur) =>
            cur.includes("fail") || cur.includes("Unsupported")
              ? cur
              : tRef.current("remote.vncDisconnected"),
          );
        };
      } catch (e) {
        if (!alive) return;
        setStatus("error");
        setStatusText(String(e));
      }
    };

    void start();
    return () => {
      alive = false;
      pendingChallengeRef.current = null;
      try {
        wsRef.current?.close();
      } catch {}
      wsRef.current = null;
      if (sessionRef.current) {
        void ultimateParityIpc.vncSessionClose(sessionRef.current.sessionId);
        sessionRef.current = null;
      }
    };
  }, [host.id, host.vnc_options, reconnectTick, sendFramebufferUpdateRequest]);

  function canvasCoords(e: React.MouseEvent<HTMLCanvasElement>) {
    const canvas = canvasRef.current;
    if (!canvas) return { x: 0, y: 0 };
    const rect = canvas.getBoundingClientRect();
    const scaleX = canvas.width / Math.max(1, rect.width);
    const scaleY = canvas.height / Math.max(1, rect.height);
    return {
      x: (e.clientX - rect.left) * scaleX,
      y: (e.clientY - rect.top) * scaleY,
    };
  }

  function sendCtrlAltDel() {
    sendKeyEvent(0xffe3, true);
    sendKeyEvent(0xffe9, true);
    sendKeyEvent(0xffff, true);
    sendKeyEvent(0xffff, false);
    sendKeyEvent(0xffe9, false);
    sendKeyEvent(0xffe3, false);
    pushToast("info", "Ctrl+Alt+Del");
  }

  async function sendClipboardToRemote() {
    try {
      const text = await navigator.clipboard.readText();
      const bytes = encodeLatin1(text);
      const pkt = new Uint8Array(8 + bytes.length);
      const dv = new DataView(pkt.buffer);
      pkt[0] = 6; // ClientCutText
      dv.setUint32(4, bytes.length);
      pkt.set(bytes, 8);
      sendRaw(pkt);
      pushToast("success", t("remote.vncClipboard"));
    } catch (e) {
      pushToast("error", String(e));
    }
  }

  function saveScreenshot() {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const url = canvas.toDataURL("image/png");
    const a = document.createElement("a");
    a.href = url;
    a.download = `vnc-${host.alias}-${Date.now()}.png`;
    a.click();
    pushToast("success", t("remote.vncScreenshot"));
  }

  return (
    <div className="fixed inset-0 z-50 flex flex-col bg-bg text-neutral-200">
      <header className="flex h-11 shrink-0 items-center justify-between gap-2 border-b border-edge bg-sidebar px-3 text-xs">
        <div className="flex min-w-0 items-center gap-2">
          <Monitor size={14} className="shrink-0 text-neutral-300" />
          <span className="truncate font-semibold text-neutral-100">{desktopName}</span>
          <span className="rounded border border-edge bg-panel px-1.5 py-0.5 font-mono text-[10px] text-weak">
            VNC · {host.host}:{host.port || 5900} · {desktopSize.w}×{desktopSize.h}
            {activeEncoding ? ` · ${activeEncoding}` : ""}
          </span>
          <span
            className={`rounded px-1.5 py-0.5 text-[10px] ${
              status === "connected"
                ? "bg-ok/15 text-ok"
                : status === "error"
                  ? "bg-danger/15 text-danger"
                  : "bg-warn/15 text-warn"
            }`}
          >
            {statusText}
          </span>
        </div>
        <div className="flex items-center gap-1">
          <button
            type="button"
            onClick={() => setFitMode((v) => !v)}
            className="toolbar-button text-[11px]"
            title={fitMode ? t("remote.vncActual") : t("remote.vncFit")}
          >
            {fitMode ? <Minimize2 size={12} /> : <Maximize2 size={12} />}
            {fitMode ? t("remote.vncFit") : t("remote.vncActual")}
          </button>
          <button
            type="button"
            onClick={() => setViewOnly((v) => !v)}
            className={`toolbar-button text-[11px] ${viewOnly ? "text-warn" : ""}`}
          >
            {viewOnly ? <EyeOff size={12} /> : <Eye size={12} />}
            {t("remote.vncViewOnly")}
          </button>
          <button type="button" onClick={sendCtrlAltDel} className="toolbar-button text-[11px]">
            <Keyboard size={12} />
            Ctrl+Alt+Del
          </button>
          <button
            type="button"
            onClick={() => void sendClipboardToRemote()}
            className="toolbar-button text-[11px]"
          >
            <Clipboard size={12} />
            {t("remote.vncClipboard")}
          </button>
          <button type="button" onClick={saveScreenshot} className="toolbar-button text-[11px]">
            <Camera size={12} />
            {t("remote.vncScreenshot")}
          </button>
          {sessionRef.current && (
            <button type="button" onClick={() => setDiagOpen(true)} className="toolbar-button text-[11px]">
              <Activity size={12} />
            </button>
          )}
          <button
            type="button"
            onClick={() => setReconnectTick((n) => n + 1)}
            className="toolbar-button text-[11px]"
            title={t("remote.vncReconnect")}
          >
            <RefreshCw size={12} />
          </button>
          <button type="button" onClick={onClose} className="toolbar-button" aria-label={t("common.close")}>
            <X size={14} />
          </button>
        </div>
      </header>

      {status === "auth" && (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            submitPromptPassword();
          }}
          className="flex items-center justify-center gap-2 border-b border-edge bg-panel px-4 py-2.5 text-xs"
        >
          <Lock size={13} className="text-warn" />
          <span className="text-weak">{t("remote.vncPasswordLabel")}</span>
          <input
            type="password"
            autoFocus
            value={promptPassword}
            onChange={(e) => setPromptPassword(e.target.value)}
            className="w-56 rounded-md border border-edge bg-bg px-2.5 py-1 text-neutral-100"
          />
          <button
            type="submit"
            className="rounded-md border border-edge bg-raised px-3 py-1 font-medium text-neutral-100 hover:bg-neutral-700/60"
          >
            {t("common.confirm")}
          </button>
        </form>
      )}

      <div
        ref={wrapperRef}
        tabIndex={0}
        onKeyDown={(e) => {
          if (status !== "connected") return;
          const sym = keyEventToX11Keysym(e.nativeEvent);
          if (sym !== null) {
            e.preventDefault();
            sendKeyEvent(sym, true);
          }
        }}
        onKeyUp={(e) => {
          if (status !== "connected") return;
          const sym = keyEventToX11Keysym(e.nativeEvent);
          if (sym !== null) {
            e.preventDefault();
            sendKeyEvent(sym, false);
          }
        }}
        className="flex min-h-0 flex-1 items-center justify-center overflow-auto bg-[#08080a] p-2 outline-none"
      >
        <canvas
          ref={canvasRef}
          width={desktopSize.w}
          height={desktopSize.h}
          onContextMenu={(e) => e.preventDefault()}
          onMouseMove={(e) => {
            const { x, y } = canvasCoords(e);
            sendPointerEvent(x, y, buttonMaskRef.current);
          }}
          onMouseDown={(e) => {
            wrapperRef.current?.focus();
            const bit = e.button === 0 ? 1 : e.button === 1 ? 2 : e.button === 2 ? 4 : 0;
            buttonMaskRef.current |= bit;
            const { x, y } = canvasCoords(e);
            sendPointerEvent(x, y, buttonMaskRef.current);
          }}
          onMouseUp={(e) => {
            const bit = e.button === 0 ? 1 : e.button === 1 ? 2 : e.button === 2 ? 4 : 0;
            buttonMaskRef.current &= ~bit;
            const { x, y } = canvasCoords(e);
            sendPointerEvent(x, y, buttonMaskRef.current);
          }}
          onWheel={(e) => {
            const { x, y } = canvasCoords(e);
            const bit = e.deltaY < 0 ? 8 : 16;
            sendPointerEvent(x, y, buttonMaskRef.current | bit);
            sendPointerEvent(x, y, buttonMaskRef.current);
          }}
          className={`rounded border border-edge shadow-2xl ${
            fitMode ? "max-h-full max-w-full object-contain" : ""
          }`}
        />
      </div>

      {diagOpen && sessionRef.current && (
        <SessionDiagnosticsDialog
          sessionId={sessionRef.current.sessionId}
          title={host.alias}
          onClose={() => setDiagOpen(false)}
        />
      )}
    </div>
  );
}
