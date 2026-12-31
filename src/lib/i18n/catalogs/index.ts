import type { Locale } from "../types";
import { coreCatalog } from "./core";
import { appCatalog } from "./app";
import { bastionCatalog } from "./bastion";
import { jumpServerCatalog } from "./jumpServer";
import { batchCatalog } from "./batch";
import { commonCatalog } from "./common";
import { hostsCatalog } from "./hosts";
import { kubeCatalog } from "./kube";
import { mcpCatalog } from "./mcp";
import { miscCatalog } from "./misc";
import { runbooksCatalog } from "./runbooks";
import { schedulerCatalog } from "./scheduler";
import { settingsCatalog } from "./settings";
import { shellCatalog } from "./shell";
import { sftpCatalog } from "./sftp";
import { vaultCatalog } from "./vault";
import { v27Catalog } from "./v27";
import { workspaceToolsCatalog } from "./workspaceTools";
import { shellParityCatalog } from "./shellParity";
import { ultimateParityCatalog } from "./ultimateParity";
import { devOpsCatalog } from "./devOps";
import { aiOpsCatalog } from "./aiOps";

export const MESSAGES: Record<Locale, Record<string, string>> = {
  zh: {
    ...coreCatalog.zh,
    ...appCatalog.zh,
    ...bastionCatalog.zh,
    ...jumpServerCatalog.zh,
    ...batchCatalog.zh,
    ...commonCatalog.zh,
    ...hostsCatalog.zh,
    ...kubeCatalog.zh,
    ...mcpCatalog.zh,
    ...miscCatalog.zh,
    ...runbooksCatalog.zh,
    ...schedulerCatalog.zh,
    ...settingsCatalog.zh,
    ...shellCatalog.zh,
    ...sftpCatalog.zh,
    ...vaultCatalog.zh,
    ...v27Catalog.zh,
    ...workspaceToolsCatalog.zh,
    ...shellParityCatalog.zh,
    ...ultimateParityCatalog.zh,
    ...devOpsCatalog.zh,
    ...aiOpsCatalog.zh,
  },
  en: {
    ...coreCatalog.en,
    ...appCatalog.en,
    ...bastionCatalog.en,
    ...jumpServerCatalog.en,
    ...batchCatalog.en,
    ...commonCatalog.en,
    ...hostsCatalog.en,
    ...kubeCatalog.en,
    ...mcpCatalog.en,
    ...miscCatalog.en,
    ...runbooksCatalog.en,
    ...schedulerCatalog.en,
    ...settingsCatalog.en,
    ...shellCatalog.en,
    ...sftpCatalog.en,
    ...vaultCatalog.en,
    ...v27Catalog.en,
    ...workspaceToolsCatalog.en,
    ...shellParityCatalog.en,
    ...ultimateParityCatalog.en,
    ...devOpsCatalog.en,
    ...aiOpsCatalog.en,
  },
};
