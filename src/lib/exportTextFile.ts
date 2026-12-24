import { ipc } from "./ipc";

export type ExportTextResult =
  | { status: "saved"; path: string }
  | { status: "cancelled" }
  | { status: "fallback"; downloaded: boolean; copied: boolean };

/**
 * Export text via Tauri's native save dialog (`export_text_file`) so WKWebView
 * reliably persists files to disk, with a delayed-revoke blob + clipboard
 * fallback when running outside Tauri (e.g. browser preview / tests).
 */
export async function exportTextFileWithFallback(
  defaultName: string,
  content: string,
  mimeType: string,
): Promise<ExportTextResult> {
  if (typeof ipc.exportTextFile === "function") {
    try {
      const savedPath = await ipc.exportTextFile(defaultName, content);
      if (savedPath === null) return { status: "cancelled" };
      if (typeof savedPath === "string" && savedPath.trim()) {
        return { status: "saved", path: savedPath };
      }
      return { status: "cancelled" };
    } catch {
      // Fall back to browser blob download + clipboard copy when native dialog is unavailable.
    }
  }

  let downloaded = false;
  try {
    if (typeof URL.createObjectURL === "function") {
      const blob = new Blob([content], { type: mimeType });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = defaultName;
      document.body.appendChild(a);
      a.click();
      a.remove();
      window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
      downloaded = true;
    }
  } catch {
    downloaded = false;
  }

  let copied = false;
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(content);
      copied = true;
    }
  } catch {
    copied = false;
  }

  return { status: "fallback", downloaded, copied };
}
