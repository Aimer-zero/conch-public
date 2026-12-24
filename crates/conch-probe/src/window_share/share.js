(() => {
  const zh = navigator.language.toLowerCase().startsWith("zh");
  const t = (cn, en) => zh ? cn : en;
  const button = document.getElementById("toggle");
  const status = document.getElementById("status");
  const key = location.hash.slice(1);
  history.replaceState(null, "", location.pathname);
  document.documentElement.lang = zh ? "zh-CN" : "en";
  document.getElementById("heading").textContent = t("共享排障窗口", "Share a diagnostic window");
  document.getElementById("notice").textContent = t(
    "选择已登录的终端窗口或堡垒机标签页。AI 查询时会收到当时的画面，包括画面中可见的敏感信息。保留本页即可继续使用电脑。",
    "Choose a signed-in terminal window or bastion tab. Each AI query receives its current image, including any visible sensitive information. Keep this page open while you work."
  );
  const choose = t("选择窗口", "Choose a window");
  button.textContent = choose;
  if (!/^[a-f0-9]{48}$/.test(key) || !navigator.mediaDevices?.getDisplayMedia || !window.ImageCapture) {
    status.textContent = t("请用 Edge 或 Chrome 打开协助程序本次显示的完整链接。", "Open the helper’s full link for this session in Edge or Chrome.");
    return;
  }

  let active = null;
  const stopped = t("共享已结束。", "Sharing has ended.");
  function stop(message) {
    const session = active;
    active = null;
    session?.track.stop();
    session?.ws?.close();
    button.textContent = choose;
    button.disabled = false;
    status.textContent = message;
  }

  async function respond(session) {
    let frame;
    try {
      if (session.track.muted || session.track.readyState !== "live") throw Error();
      frame = await session.capture.grabFrame();
      const scale = Math.min(1, 1920 / frame.width, 1440 / frame.height);
      const canvas = document.createElement("canvas");
      canvas.width = Math.max(1, Math.round(frame.width * scale));
      canvas.height = Math.max(1, Math.round(frame.height * scale));
      canvas.getContext("2d").drawImage(frame, 0, 0, canvas.width, canvas.height);
      for (const quality of [0.88, 0.67, 0.45]) {
        const blob = await new Promise(resolve => canvas.toBlob(resolve, "image/jpeg", quality));
        if (active !== session || session.ws.readyState !== WebSocket.OPEN) return;
        if (session.track.readyState !== "live" || session.track.muted) throw Error();
        if (blob && blob.size <= 192 * 1024) { session.ws.send(blob); return; }
      }
      throw Error();
    } catch {
      if (active === session && session.ws.readyState === WebSocket.OPEN) session.ws.send("unavailable");
    } finally {
      frame?.close();
    }
  }

  button.disabled = false;
  button.onclick = async () => {
    if (active) { stop(stopped); return; }
    button.disabled = true;
    let stream;
    try {
      const options = {video: {displaySurface: "window"}, audio: false, monitorTypeSurfaces: "exclude",
        surfaceSwitching: "exclude", selfBrowserSurface: "exclude", systemAudio: "exclude"};
      if (window.CaptureController) {
        options.controller = new CaptureController();
        options.controller.setFocusBehavior("no-focus-change");
      }
      stream = await navigator.mediaDevices.getDisplayMedia(options);
      const track = stream.getVideoTracks()[0];
      if (!["window", "browser"].includes(track?.getSettings().displaySurface)) throw Error();
      const session = {track, capture: new ImageCapture(track)};
      active = session;
      const ws = new WebSocket("ws://" + location.host + "/window", ["conch-window-v1", key]);
      session.ws = ws;
      track.onended = () => { if (active === session) stop(stopped); };
      ws.onopen = () => {
        if (active !== session) return;
        button.textContent = t("停止共享", "Stop sharing");
        button.disabled = false;
        status.textContent = t("正在共享所选窗口。", "Sharing the selected window.");
      };
      ws.onmessage = event => { if (active === session && event.data === "snapshot") void respond(session); };
      ws.onclose = () => { if (active === session) stop(stopped); };
    } catch {
      stream?.getTracks().forEach(track => track.stop());
      stop(t("请选择单个窗口或标签页，并允许共享。", "Select one window or tab and allow sharing."));
    }
  };
  window.addEventListener("pagehide", () => stop(stopped));
})();
