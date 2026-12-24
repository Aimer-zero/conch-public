import {
  BarChart3,
  Bot,
  Brain,
  DatabaseBackup,
  FlaskConical,
  GlobeLock,
  History,
  Info,
  KeyRound,
  Plug,
  Radio,
  RefreshCw,
  ShieldCheck,
  SlidersHorizontal,
  TerminalSquare,
  Users,
} from "lucide-react";
import { tr } from "../../lib/i18n";
import type { ProviderProtocol } from "../../lib/types";

export type SectionGroupKey =
  | "settings.groupGeneral"
  | "settings.groupAi"
  | "settings.groupSecurity"
  | "settings.groupTeam";

export const sections = [
  { id: "general", icon: SlidersHorizontal, groupKey: "settings.groupGeneral" as SectionGroupKey },
  { id: "terminal", icon: TerminalSquare },
  { id: "model", icon: Plug, groupKey: "settings.groupAi" as SectionGroupKey },
  { id: "mcp", icon: Radio },
  { id: "agent", icon: Bot },
  { id: "memory", icon: Brain },
  { id: "usage", icon: BarChart3 },
  { id: "audit", icon: History, groupKey: "settings.groupSecurity" as SectionGroupKey },
  { id: "sshKeys", icon: KeyRound },
  { id: "backup", icon: DatabaseBackup },
  { id: "sync", icon: ShieldCheck },
  { id: "team", icon: Users, groupKey: "settings.groupTeam" as SectionGroupKey },
  { id: "enterprise", icon: GlobeLock },
  { id: "experimental", icon: FlaskConical },
  { id: "update", icon: RefreshCw },
  { id: "about", icon: Info },
] as const;

export type Section = (typeof sections)[number]["id"];

export const SECTION_KEYWORDS: Record<Section, readonly string[]> = {
  general: [
    "general",
    "language",
    "locale",
    "density",
    "compact",
    "scale",
    "zoom",
    "sidebar",
    "rail",
    "tray",
    "基础",
    "通用",
    "语言",
    "密度",
    "紧凑",
    "缩放",
    "托盘",
    "侧栏",
  ],
  model: [
    "ai",
    "llm",
    "openai",
    "deepseek",
    "anthropic",
    "claude",
    "gemini",
    "azure",
    "ollama",
    "api",
    "key",
    "proxy",
    "provider",
    "prompt caching",
    "代理",
    "模型",
    "密钥",
    "接口",
  ],
  mcp: [
    "mcp",
    "claude",
    "claude code",
    "cursor",
    "codex",
    "server",
    "client",
    "stdio",
    "http",
    "bearer",
    "token",
    "port",
    "tool",
    "proposal",
    "端口",
    "外部",
    "提案",
    "审批",
  ],
  terminal: [
    "terminal",
    "theme",
    "font",
    "color",
    "copy",
    "cursor",
    "shell",
    "suggestion",
    "主题",
    "配色",
    "字号",
    "字体",
    "终端",
    "候选",
    "复制",
  ],
  agent: [
    "agent",
    "rule",
    "regex",
    "permission",
    "policy",
    "approval",
    "budget",
    "cost",
    "routing",
    "fallback",
    "compact",
    "steps",
    "cron",
    "权限",
    "规则",
    "正则",
    "预算",
    "费用",
    "路由",
    "审批",
    "会话",
  ],
  memory: ["memory", "context", "note", "knowledge", "记忆", "跨会话", "知识"],
  usage: [
    "usage",
    "token",
    "cost",
    "budget",
    "finops",
    "cache",
    "billing",
    "费用",
    "用量",
    "预算",
    "缓存",
    "统计",
  ],
  audit: ["audit", "log", "history", "security", "command", "risk", "审计", "日志", "记录", "风险", "历史"],
  sshKeys: [
    "ssh",
    "key",
    "rsa",
    "ed25519",
    "pubkey",
    "cert",
    "certificate",
    "authorized_keys",
    "passphrase",
    "ppk",
    "putty",
    "fido",
    "fido2",
    "ca",
    "cert-authority",
    "revoked",
    "known_hosts",
    "密钥",
    "私钥",
    "公钥",
    "证书",
    "吊销",
  ],
  backup: [
    "import",
    "export",
    "backup",
    "json",
    "ssh config",
    "kubeconfig",
    "k3s",
    "finalshell",
    "xshell",
    "termius",
    "tabby",
    "migrate",
    "导入",
    "导出",
    "备份",
    "迁移",
    "主机",
  ],
  sync: [
    "vault",
    "sync",
    "conchvault",
    "encrypt",
    "e2ee",
    "aes",
    "icloud",
    "git",
    "webdav",
    "cloud",
    "passphrase",
    "backup",
    "keychain",
    "加密",
    "同步",
    "云同步",
    "主口令",
    "钥匙串",
  ],
  team: ["team", "collab", "workspace", "shared", "directory", "sync", "团队", "协作", "共享", "目录"],
  enterprise: [
    "enterprise",
    "airgapped",
    "offline",
    "proxy",
    "pac",
    "ca",
    "certificate",
    "extension",
    "plugin",
    "safe mode",
    "企业",
    "离线",
    "代理",
    "证书",
    "扩展",
    "安全模式",
  ],
  experimental: [
    "experimental",
    "beta",
    "flag",
    "feature",
    "cron",
    "scheduler",
    "实验",
    "开关",
    "预览",
    "计划任务",
  ],
  update: [
    "update",
    "version",
    "upgrade",
    "release",
    "channel",
    "stable",
    "beta",
    "更新",
    "升级",
    "版本",
    "通道",
  ],
  about: [
    "about",
    "language",
    "i18n",
    "english",
    "chinese",
    "shortcut",
    "keybinding",
    "keychain",
    "credential",
    "diagnostic",
    "version",
    "关于",
    "语言",
    "快捷键",
    "钥匙串",
    "凭据",
    "诊断",
  ],
};

export const PROTOCOL_DEFAULT_URLS: Record<ProviderProtocol, string> = {
  openai: "https://api.openai.com/v1",
  anthropic: "https://api.anthropic.com/v1",
  gemini: "https://generativelanguage.googleapis.com/v1beta",
  azure: "https://YOUR_RESOURCE.openai.azure.com/openai/deployments/YOUR_DEPLOYMENT",
};

export const PROTOCOL_MODEL_PLACEHOLDERS: Record<ProviderProtocol, string> = {
  openai: "gpt-4.1",
  anthropic: "claude-sonnet-4-20250514",
  gemini: "gemini-2.5-pro",
  azure: "gpt-4o",
};

export const PROTOCOL_LABELS: Record<ProviderProtocol, string> = {
  openai: "OpenAI",
  anthropic: "Anthropic",
  gemini: "Gemini",
  azure: "Azure",
};

export interface ModelPreset {
  id: string;
  zhLabel: string;
  enLabel: string;
  name: string;
  protocol: ProviderProtocol;
  baseUrl: string;
  model: string;
  badge: string;
}

export const MODEL_PRESETS: readonly ModelPreset[] = [
  {
    id: "deepseek",
    zhLabel: "DeepSeek",
    enLabel: "DeepSeek",
    name: "deepseek",
    protocol: "openai",
    baseUrl: "https://api.deepseek.com/v1",
    model: "deepseek-chat",
    badge: "DS",
  },
  {
    id: "openai",
    zhLabel: "OpenAI",
    enLabel: "OpenAI",
    name: "openai",
    protocol: "openai",
    baseUrl: "https://api.openai.com/v1",
    model: "gpt-4.1",
    badge: "AI",
  },
  {
    id: "anthropic",
    zhLabel: "Anthropic Claude",
    enLabel: "Anthropic Claude",
    name: "claude",
    protocol: "anthropic",
    baseUrl: "https://api.anthropic.com/v1",
    model: "claude-sonnet-4-20250514",
    badge: "CL",
  },
  {
    id: "gemini",
    zhLabel: "Google Gemini",
    enLabel: "Google Gemini",
    name: "gemini",
    protocol: "gemini",
    baseUrl: "https://generativelanguage.googleapis.com/v1beta",
    model: "gemini-2.5-pro",
    badge: "GM",
  },
  {
    id: "ollama",
    zhLabel: "Ollama 本地",
    enLabel: "Ollama Local",
    name: "ollama",
    protocol: "openai",
    baseUrl: "http://127.0.0.1:11434/v1",
    model: "qwen2.5-coder:14b",
    badge: "OL",
  },
];

export const DEFAULT_AZURE_API_VERSION = "2024-10-21";
export const DEFAULTS = { name: "openai", base_url: "https://api.openai.com/v1", model: "gpt-4o-mini" };
export const TEST_TIMEOUT_MS = 20000;

export const fieldCls =
  "conch-input-glass w-full rounded-md py-1.5 pr-3 pl-8 text-xs text-neutral-100 placeholder:text-weak disabled:opacity-50";
export const secondaryButton = "ui-btn ui-btn-secondary";
export const cardActionBtn = "ui-btn ui-btn-secondary ui-btn-sm";
export const primaryButton = "ui-btn ui-btn-primary";

export { errMsg } from "../../lib/error";

export function providerBadge(profileName: string, protocol?: ProviderProtocol): string {
  if (protocol === "anthropic") return "CL";
  if (protocol === "gemini") return "GM";
  if (protocol === "azure") return "AZ";
  const lower = profileName.toLowerCase();
  if (lower.includes("deepseek")) return "DS";
  if (lower.includes("claude") || lower.includes("anthropic")) return "CL";
  if (lower.includes("gemini")) return "GM";
  if (lower.includes("azure")) return "AZ";
  if (lower.includes("ollama") || lower.includes("local")) return "OL";
  return "AI";
}

export function getSettingsShortcuts(en: boolean): [string, string][] {
  return [
    ["⌘K / Ctrl+K", tr(en, "settings.openCommandPalette")],
    ["⌘⇧K / Ctrl+Shift+K", tr(en, "settings.inlineShellAiCommandBar")],
    ["⌘I / Ctrl+I", tr(en, "settings.switchShellAgent")],
    ["⌘D / Ctrl+Shift+D", tr(en, "settings.splitPaneHorizontally")],
    ["⌘⇧D", tr(en, "settings.splitPaneVertically")],
    ["⌘T / ⌘W", tr(en, "settings.newLocalTerminalClosePane")],
    ["⌘1 – ⌘9", tr(en, "settings.jumpToWorkspaceTab1")],
    ["⌘↵ / Ctrl+↵", tr(en, "settings.approveAgentCommandSteerNow")],
    ["⌘E / Ctrl+E", tr(en, "settings.editPendingAgentCommand")],
    ["⌘⌫ / Ctrl+⌫", tr(en, "settings.rejectPendingAgentCommand")],
    [": / / (K8s)", tr(en, "settings.jumpK8sResourceFilterTable")],
  ];
}
