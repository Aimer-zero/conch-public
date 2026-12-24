export const sftpBtn =
  "inline-flex h-7 items-center justify-center gap-1 rounded-md border border-white/[0.09] bg-white/[0.04] px-2 text-[11px] text-neutral-200 transition-colors hover:border-white/[0.18] hover:bg-white/[0.09] hover:text-white disabled:opacity-40 disabled:cursor-not-allowed";

export const sftpActiveToggle = "!border-white/[0.18] !bg-white/[0.11] font-medium !text-white";

export const sftpPrimaryMini =
  "inline-flex h-7 items-center justify-center gap-1 rounded-md bg-neutral-100 px-2.5 text-[11px] font-medium text-bg transition-colors hover:bg-white disabled:opacity-40 disabled:cursor-not-allowed";

export const sftpDangerBtn =
  "inline-flex h-7 items-center justify-center gap-1 rounded-md border border-danger/25 bg-danger/10 px-2 text-[11px] text-danger transition-colors hover:border-danger/45 hover:bg-danger/20 disabled:opacity-40 disabled:cursor-not-allowed";

export { formatBytes } from "../../lib/format";

// russh_sftp 的状态错误自带 "Permission denied: Permission denied" 形式（状态码 + 服务器消息）。
export const collapseSftpError = (message: string): string =>
  message.replace(/(Permission denied|权限不足)(?:: \1)+/gi, "$1");

export const joinRemotePath = (dir: string, name: string): string => `${dir.replace(/\/$/, "")}/${name}`;

export const isArchiveFile = (name: string): boolean =>
  /(\.tar\.gz|\.tgz|\.tar\.bz2|\.tar\.xz|\.tar|\.zip)$/i.test(name);
