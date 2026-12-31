import { invoke } from "@tauri-apps/api/core";
import { errMsg } from "./error";
import { translate } from "./i18n";
import type { HostEnvTag } from "./types";

export const OPEN_JUMP_SERVER_EVENT = "conch-open-jumpserver";

export function requestJumpServerLogin() {
  window.dispatchEvent(new Event(OPEN_JUMP_SERVER_EVENT));
}

export type JumpServerEnv = Exclude<HostEnvTag, "">;

export interface JumpServerChoice {
  id: string;
  label: string;
}

export interface JumpServerConnection {
  handle: string;
  asset: JumpServerChoice;
  account: JumpServerChoice;
}

interface JumpServerLogin {
  requestId: string;
  gateway: string;
  username: string;
  password: string;
  otp: string;
  fingerprint: string;
}

// 错误可能包含上游响应，只展示已知错误代码对应的本地提示。
export function jumpServerError(error: unknown): string {
  const code = errMsg(error).match(
    /\bJMS_(GATEWAY|FINGERPRINT|TLS|NETWORK|LOGIN|MFA|APPROVAL_DENIED|EXPIRED|PERMISSION|PROTOCOL|CLOSED|BUSY|SCOPE|WAITING|TIMEOUT)\b/,
  )?.[0];
  return translate(`jumpServer.error.${code ?? "unknown"}`);
}

export const jumpServer = {
  certificate: (gateway: string) => invoke<string>("jumpserver_certificate", { gateway }),
  login: (credentials: JumpServerLogin) => invoke<string>("jumpserver_login", { ...credentials }),
  cancelLogin: (requestId: string) => invoke<void>("jumpserver_cancel_login", { requestId }).catch(() => {}),
  organizations: (handle: string) => invoke<JumpServerChoice[]>("jumpserver_organizations", { handle }),
  assets: (handle: string, search: string, orgId: string) =>
    invoke<JumpServerChoice[]>("jumpserver_assets", { handle, search, orgId }),
  accounts: (handle: string, assetId: string) =>
    invoke<JumpServerChoice[]>("jumpserver_accounts", { handle, assetId }),
  logout: (handle: string) => invoke<void>("jumpserver_logout", { handle }).catch(() => {}),
  open: (sid: string, { handle, asset, account }: JumpServerConnection) =>
    invoke<void>("jumpserver_open", {
      handle,
      assetId: asset.id,
      accountId: account.id,
      sid,
      cols: 100,
      rows: 30,
    }),
  grant: (sid: string, env: JumpServerEnv | null) => invoke<void>("jumpserver_grant", { sid, env }),
};
