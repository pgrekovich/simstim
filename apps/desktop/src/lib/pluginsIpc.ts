import { invoke } from "@tauri-apps/api/core";

export interface PluginViewSpec {
  id: string;
  slot: "session.tab" | "session.drawer" | "sidebar.view";
  title: string;
  icon?: string | null;
}

export interface PluginActionSpec {
  id: string;
  slot: "session.action";
  title: string;
  allow_while_recording?: boolean;
}

export interface PluginSelectOption {
  value: string;
  label: string;
}

export interface PluginSettingSpec {
  key: string;
  type: "string" | "number" | "boolean" | "select" | "secret";
  label: string;
  description?: string | null;
  default?: unknown;
  options?: PluginSelectOption[];
}

export interface PluginManifest {
  schema_version: number;
  id: string;
  name: string;
  version: string;
  description: string;
  author: string;
  homepage?: string | null;
  min_simstim_version?: string | null;
  entry: string;
  background_entry?: string | null;
  permissions: string[];
  hooks: string[];
  views: PluginViewSpec[];
  actions: PluginActionSpec[];
  settings: PluginSettingSpec[];
}

export interface InstalledPluginInfo {
  id: string;
  dir_path: string;
  enabled: boolean;
  audio_granted: boolean;
  is_symlink: boolean;
  source: "catalog" | "local" | string;
  manifest: PluginManifest | null;
  readme: string | null;
  error: string | null;
}

export interface CatalogFileEntry {
  path: string;
  sha256: string;
  bytes: number;
}

export interface CatalogPluginEntry {
  id: string;
  name: string;
  version: string;
  description: string;
  author: string;
  homepage?: string | null;
  min_simstim_version?: string | null;
  permissions: string[];
  hooks: string[];
  views: PluginViewSpec[];
  actions: PluginActionSpec[];
  readme?: string | null;
  commit?: string | null;
  files: CatalogFileEntry[];
  installed_version?: string | null;
  compatible: boolean;
}

export interface PluginSettingsOut {
  values: Record<string, unknown>;
  configured_secrets: Record<string, boolean>;
}

export interface PluginCallData {
  path: string;
  title: string;
  date: string;
  durationSecs: number | null;
  people: string[];
  frontmatter: Record<string, string>;
  notes: string;
  summary: string;
  summaryModel: string | null;
  transcript: string;
  hasAudio: boolean;
  isRecording: boolean;
}

export interface PluginCallCreateInput {
  title?: string;
  date?: string;
  people?: string[];
  frontmatter?: Record<string, string>;
  notes?: string;
  summary?: string;
  transcript?: string;
}

export interface PluginCallPatch {
  title?: string;
  people?: string[];
  frontmatter?: Record<string, string | null>;
  notes?: string;
  summary?: string;
  summaryModel?: string;
  transcript?: string;
  expectedNotes?: string;
  expectedSummary?: string;
  expectedTranscript?: string;
}

export interface PluginAudioInfo {
  format: "aac" | "flac" | "wav" | string;
  mimeType: string;
  bytes: number;
  sampleRateHz: number;
  channels: number;
  channelLayout: ["me", "them"];
  url: string;
}

export interface PluginWorkspaceFileEntry {
  relPath: string;
  bytes: number;
  modifiedMs: number;
}

export interface PluginHttpRequest {
  method?: string;
  headers?: Record<string, string>;
  body?: string;
  bodyEncoding?: "utf8" | "base64";
  bodyFromCallAudio?: string;
  multipartCallAudio?: {
    path: string;
    fieldName?: string;
    fields?: Record<string, string>;
  };
  timeoutMs?: number;
}

export interface PluginHttpResponse {
  status: number;
  ok: boolean;
  headers: Record<string, string>;
  text: string;
}

export interface PluginAiCompletion {
  text: string;
  modelLabel: string;
}

export interface SessionUpdatedPayload {
  path: string;
  fields: string[];
  source_plugin_id: string | null;
}

export interface PluginHookEventPayload {
  delivery_id: string | null;
  plugin_ids: string[];
  hook: string;
  path: string;
}

export interface PermissionChip {
  key: string;
  label: string;
  sensitive?: boolean;
}

export function describePluginPermissions(permissions: string[]): PermissionChip[] {
  const chips: PermissionChip[] = [];
  const seen = new Set<string>();
  const add = (key: string, label: string, sensitive = false) => {
    if (seen.has(key)) return;
    seen.add(key);
    chips.push({ key, label, sensitive });
  };

  for (const perm of permissions) {
    if (perm === "calls:write") add("calls:write", "Edits calls & transcripts", true);
    else if (perm === "calls:read" && !permissions.includes("calls:write")) add("calls:read", "Reads calls");
    else if (perm === "audio:read") add("audio:read", "Reads call audio", true);
    else if (perm === "live:read") add("live:read", "Live recording text");
    else if (perm === "workspace:write") add("workspace:write", "Writes notes-folder files", true);
    else if (perm === "workspace:read" && !permissions.includes("workspace:write")) add("workspace:read", "Reads notes-folder files");
    else if (perm === "loops:write") add("loops:write", "Updates Open loops");
    else if (perm === "loops:read" && !permissions.includes("loops:write")) add("loops:read", "Reads Open loops");
    else if (perm === "ai:complete") add("ai:complete", "Uses your AI");
    else if (perm === "secrets") add("secrets", "Keychain secrets");
    else if (perm === "network") add("network", "Network (any host)", true);
    else if (perm.startsWith("network:")) {
      const host = perm.slice("network:".length);
      add(perm, `Network (${host})`, true);
    }
  }
  return chips;
}

export function pluginAudioConsentInfo(permissions: string[]): {
  needsAudio: boolean;
  hasNetwork: boolean;
  networkLabel: string | null;
} {
  const needsAudio = permissions.includes("audio:read");
  const wildcard = permissions.includes("network");
  const scoped = permissions
    .filter((p) => p.startsWith("network:"))
    .map((p) => p.slice("network:".length));
  const hasNetwork = wildcard || scoped.length > 0;
  const networkLabel = wildcard
    ? "any external server"
    : scoped.length > 0
      ? scoped.join(", ")
      : null;
  return { needsAudio, hasNetwork, networkLabel };
}

function hasTauriBridge(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export async function pluginsDirPath(): Promise<string> {
  return invoke("plugins_dir_path");
}

export async function pluginsList(): Promise<InstalledPluginInfo[]> {
  try {
    return await invoke<InstalledPluginInfo[]>("plugins_list");
  } catch (err) {
    // In jsdom unit tests that do not mock Tauri's core bridge, treat plugins as empty.
    if (!hasTauriBridge()) return [];
    throw err;
  }
}

export function pluginsSetEnabled(
  pluginId: string,
  enabled: boolean,
  grantAudio?: boolean,
): Promise<void> {
  return invoke("plugins_set_enabled", {
    pluginId,
    enabled,
    grantAudio: grantAudio ?? null,
  });
}

export function pluginsSetAudioGrant(pluginId: string, granted: boolean): Promise<void> {
  return invoke("plugins_set_audio_grant", { pluginId, granted });
}

export function pluginsInstallLocal(
  sourceDir: string,
  symlink = false,
): Promise<InstalledPluginInfo> {
  return invoke("plugins_install_local", { sourceDir, symlink });
}

export function pluginsUninstall(pluginId: string, deleteData = false): Promise<void> {
  return invoke("plugins_uninstall", { pluginId, deleteData });
}

export function pluginsGetSettings(pluginId: string): Promise<PluginSettingsOut> {
  return invoke("plugins_get_settings", { pluginId });
}

export function pluginsSaveSettings(
  pluginId: string,
  values: Record<string, unknown>,
  secrets: Record<string, string | null>,
): Promise<PluginSettingsOut> {
  return invoke("plugins_save_settings", { pluginId, values, secrets });
}

export function pluginsBrowseCatalog(): Promise<CatalogPluginEntry[]> {
  return invoke("plugins_browse_catalog");
}

export function pluginsInstallCatalog(
  entry: CatalogPluginEntry,
  grantAudio: boolean,
): Promise<InstalledPluginInfo> {
  return invoke("plugins_install_catalog", { entry, grantAudio });
}

export function pluginHookComplete(deliveryId: string): Promise<void> {
  return invoke("plugin_hook_complete", { deliveryId });
}

export function pluginGetRuntimeSettings(pluginId: string): Promise<Record<string, unknown>> {
  return invoke("plugin_get_runtime_settings", { pluginId });
}

export function pluginStorageGet(pluginId: string, key: string): Promise<unknown> {
  return invoke("plugin_storage_get", { pluginId, key });
}

export function pluginStorageSet(pluginId: string, key: string, value: unknown): Promise<void> {
  return invoke("plugin_storage_set", { pluginId, key, value });
}

export function pluginStorageDelete(pluginId: string, key: string): Promise<void> {
  return invoke("plugin_storage_delete", { pluginId, key });
}

export function pluginStorageListKeys(pluginId: string): Promise<string[]> {
  return invoke("plugin_storage_list_keys", { pluginId });
}

export function pluginSecretGet(pluginId: string, key: string): Promise<string | null> {
  return invoke("plugin_secret_get", { pluginId, key });
}

export function pluginSecretSet(pluginId: string, key: string, value: string): Promise<void> {
  return invoke("plugin_secret_set", { pluginId, key, value });
}

export function pluginSecretDelete(pluginId: string, key: string): Promise<void> {
  return invoke("plugin_secret_delete", { pluginId, key });
}

export function pluginCallsList(pluginId: string): Promise<unknown[]> {
  return invoke("plugin_calls_list", { pluginId });
}

export function pluginCallsSearch(pluginId: string, query: string): Promise<unknown[]> {
  return invoke("plugin_calls_search", { pluginId, query });
}

export function pluginCallsRead(pluginId: string, path: string): Promise<PluginCallData> {
  return invoke("plugin_calls_read", { pluginId, path });
}

export function pluginCallsCreate(
  pluginId: string,
  input: PluginCallCreateInput,
): Promise<{ path: string }> {
  return invoke("plugin_calls_create", { pluginId, input });
}

export function pluginCallsUpdate(
  pluginId: string,
  path: string,
  patch: PluginCallPatch,
): Promise<PluginCallData | null> {
  return invoke("plugin_calls_update", { pluginId, path, patch });
}

export function pluginCallsGetAudio(
  pluginId: string,
  path: string,
): Promise<PluginAudioInfo | null> {
  return invoke("plugin_calls_get_audio", { pluginId, path });
}

export function pluginWorkspaceList(
  pluginId: string,
  subdir: string | null,
): Promise<PluginWorkspaceFileEntry[]> {
  return invoke("plugin_workspace_list", { pluginId, subdir });
}

export function pluginWorkspaceRead(pluginId: string, relPath: string): Promise<string> {
  return invoke("plugin_workspace_read", { pluginId, relPath });
}

export function pluginWorkspaceWrite(
  pluginId: string,
  relPath: string,
  content: string,
  expectedContent: string | null,
): Promise<void> {
  return invoke("plugin_workspace_write", {
    pluginId,
    relPath,
    content,
    expectedContent,
  });
}

export function pluginWorkspaceDelete(pluginId: string, relPath: string): Promise<void> {
  return invoke("plugin_workspace_delete", { pluginId, relPath });
}

export function pluginLoopsRead(pluginId: string): Promise<unknown> {
  return invoke("plugin_loops_read", { pluginId });
}

export function pluginLoopsSave(
  pluginId: string,
  body: string,
  expectedBody: string | null,
): Promise<unknown> {
  return invoke("plugin_loops_save", { pluginId, body, expectedBody });
}

export function pluginHttpFetch(
  pluginId: string,
  url: string,
  init: PluginHttpRequest,
): Promise<PluginHttpResponse> {
  return invoke("plugin_http_fetch", { pluginId, url, init });
}

export function pluginAiComplete(
  pluginId: string,
  prompt: string,
  system?: string,
): Promise<PluginAiCompletion> {
  return invoke("plugin_ai_complete", {
    pluginId,
    prompt,
    system: system ?? null,
  });
}
