import React, { lazy, Suspense } from "react";
import ReactDOM from "react-dom/client";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { Startup } from "./components/Startup";
import { kubeWindowId } from "./lib/kubeWorkspace";

const KubernetesWindow = lazy(() =>
  import("./components/kube/KubernetesWindow").then((m) => ({ default: m.KubernetesWindow })),
);
import "./index.css";
import { registerFormIme } from "./lib/composition";
import { registerContextMenuGuard } from "./lib/contextMenuGuard";
import { ensureLocaleLoaded, getLocale } from "./lib/i18n";
import { applyUiPrefs, readUiPrefs } from "./lib/uiPrefs";

applyUiPrefs(readUiPrefs());

if (/\bWindows NT\b/i.test(navigator.userAgent)) {
  document.documentElement.dataset.platform = "windows";
} else if (/\bMac OS X\b/i.test(navigator.userAgent) && "__TAURI_INTERNALS__" in window) {
  // The main window uses an overlay title bar on macOS; the app title bar reserves the traffic-light inset.
  document.documentElement.dataset.platform = "macos";
}

const disposeFormIme = registerFormIme(
  document,
  /AppleWebKit/.test(navigator.userAgent) && !/Chrome|Chromium|Edg/.test(navigator.userAgent),
);
const disposeContextMenuGuard = registerContextMenuGuard(document);
if (import.meta.hot) {
  import.meta.hot.dispose(disposeFormIme);
  import.meta.hot.dispose(disposeContextMenuGuard);
}

void ensureLocaleLoaded(getLocale()).finally(() => {
  ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
    <React.StrictMode>
      <ErrorBoundary fullScreen>
        {kubeWindowId() ? (
          <Suspense fallback={<div className="h-screen w-screen bg-bg" />}>
            <KubernetesWindow />
          </Suspense>
        ) : (
          <Startup />
        )}
      </ErrorBoundary>
    </React.StrictMode>,
  );
});
