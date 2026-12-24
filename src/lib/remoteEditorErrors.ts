import { getLocale, translate } from "./i18n";

const errorKeys: Record<string, string> = {
  EDITOR_OWNERSHIP_UNKNOWN: "editor.ownershipUnknown",
  EDITOR_BACKUP_PERMISSIONS: "editor.backupPermissions",
  EDITOR_METADATA_MISMATCH: "editor.metadataMismatch",
  EDITOR_PRIVATE_DIRECTORY: "editor.privateDirectory",
  EDITOR_OWNERSHIP_FAILED: "editor.ownershipFailed",
};

export function remoteEditorError(error: unknown): string {
  const raw = error instanceof Error ? error.message : String(error);
  const code = raw.match(/^EDITOR_[A-Z_]+/)?.[0];
  if (!code || !errorKeys[code]) return String(error);
  const suffix = raw.slice(code.length).replace(/^[：:]\s*/, "");
  const marker = suffix.indexOf("；备份：");
  let detail = marker < 0 ? suffix : suffix.slice(0, marker);
  const backup = marker < 0 ? "" : suffix.slice(marker + "；备份：".length);
  // Translate our diagnostics, leaving remote stderr and file paths intact.
  if (getLocale() === "en") {
    if (/^退出码 \d+$/.test(detail)) detail = detail.replace(/^退出码/, translate("editor.exitCode"));
    if (detail === "远端通道异常关闭") detail = translate("editor.channelClosed");
  }
  return [translate(errorKeys[code]), detail, backup ? `${translate("editor.backupDetail")}: ${backup}` : ""]
    .filter(Boolean)
    .join(" ");
}
