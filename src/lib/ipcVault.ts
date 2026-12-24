import { invoke } from "@tauri-apps/api/core";
import type {
  UpdateChannel,
  VaultMergeStrategy,
  VaultSyncConfig,
  VaultSyncConfigInput,
  VaultSyncSummary,
} from "./types";

export const ipcVault = {
  vaultSyncConfigGet: () => invoke<VaultSyncConfig>("vault_sync_config_get"),
  vaultSyncConfigSave: (input: VaultSyncConfigInput) =>
    invoke<VaultSyncConfig>("vault_sync_config_save", { input }),
  vaultExportEncrypted: (passphrase: string, includeCredentials: boolean) =>
    invoke<string | null>("vault_export_encrypted", { passphrase, includeCredentials }),
  vaultImportEncrypted: (passphrase: string, mergeStrategy: VaultMergeStrategy) =>
    invoke<VaultSyncSummary>("vault_import_encrypted", { passphrase, mergeStrategy }),
  vaultSyncPush: (passphrase: string) => invoke<VaultSyncSummary>("vault_sync_push", { passphrase }),
  vaultSyncPull: (passphrase: string, mergeStrategy: VaultMergeStrategy) =>
    invoke<VaultSyncSummary>("vault_sync_pull", { passphrase, mergeStrategy }),
  updateChannelGet: () => invoke<UpdateChannel>("update_channel_get"),
  updateChannelSet: (channel: UpdateChannel) => invoke<UpdateChannel>("update_channel_set", { channel }),
};
