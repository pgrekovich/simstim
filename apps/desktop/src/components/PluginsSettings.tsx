import { useCallback, useEffect, useMemo, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
import { ExternalLink, FolderOpen, Link2, Puzzle, RefreshCw, ShieldAlert } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  describePluginPermissions,
  pluginAudioConsentInfo,
  pluginsBrowseCatalog,
  pluginsDirPath,
  pluginsGetSettings,
  pluginsInstallCatalog,
  pluginsInstallLocal,
  pluginsList,
  pluginsSaveSettings,
  pluginsSetAudioGrant,
  pluginsSetEnabled,
  pluginsUninstall,
  type CatalogPluginEntry,
  type InstalledPluginInfo,
  type PluginManifest,
  type PluginSettingsOut,
} from "@/lib/pluginsIpc";
import { cn } from "@/lib/utils";
import { usePluginHost } from "@/plugins/PluginHost";

type PendingAudioPrompt =
  | {
      kind: "enable";
      pluginId: string;
      pluginName: string;
      permissions: string[];
    }
  | {
      kind: "grant-only";
      pluginId: string;
      pluginName: string;
      permissions: string[];
    }
  | {
      kind: "install-catalog";
      entry: CatalogPluginEntry;
    };

function PluginSettingsEditor({
  pluginId,
  manifest,
  onSaved,
}: {
  pluginId: string;
  manifest: PluginManifest;
  onSaved: () => void;
}) {
  const [loaded, setLoaded] = useState<PluginSettingsOut | null>(null);
  const [values, setValues] = useState<Record<string, unknown>>({});
  const [secretInputs, setSecretInputs] = useState<Record<string, string>>({});
  const [clearedSecrets, setClearedSecrets] = useState<Set<string>>(() => new Set());
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [savedFlash, setSavedFlash] = useState(false);

  useEffect(() => {
    let active = true;
    pluginsGetSettings(pluginId)
      .then((res) => {
        if (!active) return;
        setLoaded(res);
        setValues(res.values);
      })
      .catch((err) => {
        if (active) setError(String(err));
      });
    return () => {
      active = false;
    };
  }, [pluginId]);

  async function handleSave() {
    if (saving) return;
    setSaving(true);
    setError(null);
    try {
      const secretsPatch: Record<string, string | null> = {};
      for (const spec of manifest.settings) {
        if (spec.type !== "secret") continue;
        const typed = secretInputs[spec.key]?.trim() ?? "";
        if (typed.length > 0) {
          secretsPatch[spec.key] = typed;
        } else if (clearedSecrets.has(spec.key)) {
          secretsPatch[spec.key] = null;
        }
      }
      const res = await pluginsSaveSettings(pluginId, values, secretsPatch);
      setLoaded(res);
      setValues(res.values);
      setSecretInputs({});
      setClearedSecrets(new Set());
      setSavedFlash(true);
      window.setTimeout(() => setSavedFlash(false), 1500);
      onSaved();
    } catch (err) {
      setError(String(err));
    } finally {
      setSaving(false);
    }
  }

  if (!loaded && !error) {
    return <p className="text-xs text-muted-foreground">Loading plugin settings...</p>;
  }

  return (
    <div className="mt-2 flex flex-col gap-3 rounded-[9px] border border-border bg-card/60 p-3.5">
      {manifest.settings.map((spec) => {
        const fieldId = `plugin-setting-${pluginId}-${spec.key}`;
        if (spec.type === "boolean") {
          const checked = Boolean(values[spec.key] ?? spec.default ?? false);
          return (
            <div key={spec.key} className="flex items-center justify-between gap-4">
              <div className="min-w-0">
                <Label htmlFor={fieldId} className="text-[12.5px] font-medium">
                  {spec.label}
                </Label>
                {spec.description && (
                  <p className="text-[11px] text-muted-foreground">{spec.description}</p>
                )}
              </div>
              <Checkbox
                variant="switch"
                id={fieldId}
                checked={checked}
                onCheckedChange={(c) =>
                  setValues((prev) => ({ ...prev, [spec.key]: c === true }))
                }
              />
            </div>
          );
        }

        if (spec.type === "select") {
          const val = String(values[spec.key] ?? spec.default ?? spec.options?.[0]?.value ?? "");
          return (
            <div key={spec.key} className="flex flex-col gap-1">
              <Label htmlFor={fieldId} className="text-[12.5px] font-medium">
                {spec.label}
              </Label>
              {spec.description && (
                <p className="text-[11px] text-muted-foreground">{spec.description}</p>
              )}
              <select
                id={fieldId}
                value={val}
                onChange={(e) =>
                  setValues((prev) => ({ ...prev, [spec.key]: e.target.value }))
                }
                className="h-8 rounded-[7px] border border-input bg-background px-2.5 text-[12.5px]"
              >
                {(spec.options ?? []).map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
            </div>
          );
        }

        if (spec.type === "secret") {
          const hasSaved = Boolean(loaded?.configured_secrets[spec.key]) && !clearedSecrets.has(spec.key);
          return (
            <div key={spec.key} className="flex flex-col gap-1">
              <div className="flex items-center justify-between gap-2">
                <Label htmlFor={fieldId} className="text-[12.5px] font-medium">
                  {spec.label}{" "}
                  {hasSaved && (
                    <span className="font-normal text-muted-foreground">(saved in Keychain)</span>
                  )}
                </Label>
                {hasSaved && (
                  <button
                    type="button"
                    onClick={() =>
                      setClearedSecrets((prev) => {
                        const next = new Set(prev);
                        next.add(spec.key);
                        return next;
                      })
                    }
                    className="text-[11px] text-muted-foreground underline-offset-2 hover:text-destructive hover:underline"
                  >
                    Remove secret
                  </button>
                )}
              </div>
              {spec.description && (
                <p className="text-[11px] text-muted-foreground">{spec.description}</p>
              )}
              <Input
                id={fieldId}
                type="password"
                autoComplete="off"
                value={secretInputs[spec.key] ?? ""}
                placeholder={hasSaved ? "Leave blank to keep saved secret" : "Enter secret..."}
                onChange={(e) =>
                  setSecretInputs((prev) => ({ ...prev, [spec.key]: e.target.value }))
                }
                className="h-8 text-[12.5px]"
              />
            </div>
          );
        }

        const isNumber = spec.type === "number";
        const currentVal = values[spec.key] ?? spec.default ?? "";
        return (
          <div key={spec.key} className="flex flex-col gap-1">
            <Label htmlFor={fieldId} className="text-[12.5px] font-medium">
              {spec.label}
            </Label>
            {spec.description && (
              <p className="text-[11px] text-muted-foreground">{spec.description}</p>
            )}
            <Input
              id={fieldId}
              type={isNumber ? "number" : "text"}
              value={String(currentVal)}
              onChange={(e) =>
                setValues((prev) => ({
                  ...prev,
                  [spec.key]: isNumber && e.target.value !== "" ? Number(e.target.value) : e.target.value,
                }))
              }
              className="h-8 text-[12.5px]"
            />
          </div>
        );
      })}

      {error && <p className="text-xs text-destructive">{error}</p>}

      <div className="flex items-center justify-end gap-2 pt-1">
        {savedFlash && <span className="text-[11px] text-muted-foreground">Saved</span>}
        <Button size="sm" onClick={() => void handleSave()} disabled={saving}>
          {saving ? "Saving..." : "Save settings"}
        </Button>
      </div>
    </div>
  );
}

export function PluginsSettings({ open: isOpen }: { open: boolean }) {
  const { refreshPlugins, reloadPlugin } = usePluginHost();
  const [tab, setTab] = useState<"installed" | "browse">("installed");
  const [installed, setInstalled] = useState<InstalledPluginInfo[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [configuringId, setConfiguringId] = useState<string | null>(null);
  const [confirmRemoveId, setConfirmRemoveId] = useState<string | null>(null);
  const [deletePluginData, setDeletePluginData] = useState(false);
  const [reloadedId, setReloadedId] = useState<string | null>(null);

  // Browse tab state: never fetched until the user switches to "browse" or clicks Refresh.
  const [catalog, setCatalog] = useState<CatalogPluginEntry[] | null>(null);
  const [catalogLoading, setCatalogLoading] = useState(false);
  const [catalogError, setCatalogError] = useState<string | null>(null);
  const [searchQuery, setSearchQuery] = useState("");

  // Explicit audio access approval modal (`"audio:read"`).
  const [audioPrompt, setAudioPrompt] = useState<PendingAudioPrompt | null>(null);

  const loadInstalled = useCallback(async () => {
    try {
      const list = await pluginsList();
      setInstalled(list);
    } catch (err) {
      setError(String(err));
    }
  }, []);

  useEffect(() => {
    if (!isOpen) return;
    void loadInstalled();
  }, [isOpen, loadInstalled]);

  const loadCatalog = useCallback(async () => {
    setCatalogLoading(true);
    setCatalogError(null);
    try {
      const entries = await pluginsBrowseCatalog();
      setCatalog(entries);
    } catch (err) {
      setCatalogError(String(err));
    } finally {
      setCatalogLoading(false);
    }
  }, []);

  useEffect(() => {
    if (!isOpen || tab !== "browse" || catalog !== null || catalogLoading) return;
    void loadCatalog();
  }, [catalog, catalogLoading, isOpen, loadCatalog, tab]);

  async function handlePickLocalFolder(symlink: boolean) {
    setError(null);
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title: symlink ? "Link development plugin folder" : "Install plugin from folder",
      });
      if (!selected || typeof selected !== "string") return;
      const info = await pluginsInstallLocal(selected, symlink);
      await loadInstalled();
      await refreshPlugins();
      setTab("installed");
      setReloadedId(info.id);
      window.setTimeout(() => setReloadedId(null), 1500);
    } catch (err) {
      setError(String(err));
    }
  }

  async function handleOpenPluginsDir() {
    try {
      const dir = await pluginsDirPath();
      await revealItemInDir(dir);
    } catch (err) {
      setError(String(err));
    }
  }

  async function applyEnable(pluginId: string, enabled: boolean, grantAudio?: boolean) {
    setBusyId(pluginId);
    setError(null);
    try {
      await pluginsSetEnabled(pluginId, enabled, grantAudio);
      await loadInstalled();
      await refreshPlugins();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusyId(null);
    }
  }

  function handleToggleEnabled(item: InstalledPluginInfo, nextEnabled: boolean) {
    if (!nextEnabled) {
      void applyEnable(item.id, false);
      return;
    }
    const perms = item.manifest?.permissions ?? [];
    if (perms.includes("audio:read") && !item.audio_granted) {
      setAudioPrompt({
        kind: "enable",
        pluginId: item.id,
        pluginName: item.manifest?.name ?? item.id,
        permissions: perms,
      });
      return;
    }
    void applyEnable(item.id, true);
  }

  async function applyAudioGrant(pluginId: string, granted: boolean) {
    setBusyId(pluginId);
    setError(null);
    try {
      await pluginsSetAudioGrant(pluginId, granted);
      await loadInstalled();
      await refreshPlugins();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusyId(null);
    }
  }

  function handleToggleAudioGrant(item: InstalledPluginInfo, nextGranted: boolean) {
    if (!nextGranted) {
      void applyAudioGrant(item.id, false);
      return;
    }
    setAudioPrompt({
      kind: "grant-only",
      pluginId: item.id,
      pluginName: item.manifest?.name ?? item.id,
      permissions: item.manifest?.permissions ?? [],
    });
  }

  async function applyInstallCatalog(entry: CatalogPluginEntry, grantAudio: boolean) {
    setBusyId(entry.id);
    setCatalogError(null);
    try {
      await pluginsInstallCatalog(entry, grantAudio);
      await loadInstalled();
      await refreshPlugins();
      setCatalog((prev) =>
        prev
          ? prev.map((c) =>
              c.id === entry.id ? { ...c, installed_version: entry.version } : c,
            )
          : prev,
      );
    } catch (err) {
      setCatalogError(String(err));
    } finally {
      setBusyId(null);
    }
  }

  function handleClickInstallCatalog(entry: CatalogPluginEntry) {
    if (entry.permissions.includes("audio:read")) {
      setAudioPrompt({ kind: "install-catalog", entry });
      return;
    }
    void applyInstallCatalog(entry, false);
  }

  async function handleReload(pluginId: string) {
    setBusyId(pluginId);
    setError(null);
    try {
      await reloadPlugin(pluginId);
      await loadInstalled();
      setReloadedId(pluginId);
      window.setTimeout(() => setReloadedId((cur) => (cur === pluginId ? null : cur)), 1500);
    } catch (err) {
      setError(String(err));
    } finally {
      setBusyId(null);
    }
  }

  async function handleConfirmRemove(pluginId: string) {
    setBusyId(pluginId);
    setError(null);
    try {
      await pluginsUninstall(pluginId, deletePluginData);
      setConfirmRemoveId(null);
      setDeletePluginData(false);
      await loadInstalled();
      await refreshPlugins();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusyId(null);
    }
  }

  const filteredCatalog = useMemo(() => {
    if (!catalog) return [];
    const q = searchQuery.trim().toLowerCase();
    if (!q) return catalog;
    return catalog.filter(
      (item) =>
        item.name.toLowerCase().includes(q) ||
        item.id.toLowerCase().includes(q) ||
        item.description.toLowerCase().includes(q) ||
        item.author.toLowerCase().includes(q),
    );
  }, [catalog, searchQuery]);

  const promptPermissions =
    audioPrompt?.kind === "install-catalog"
      ? audioPrompt.entry.permissions
      : audioPrompt?.permissions ?? [];
  const promptName =
    audioPrompt?.kind === "install-catalog"
      ? audioPrompt.entry.name
      : audioPrompt?.pluginName ?? "";
  const audioConsent = pluginAudioConsentInfo(promptPermissions);

  return (
    <section id="settings-plugins" className="flex flex-col gap-2.5">
      <div className="flex items-center justify-between gap-3">
        <h2 className="text-[11px] font-semibold uppercase tracking-[0.06em] text-muted-foreground">
          Plugins
        </h2>
        <div
          role="tablist"
          aria-label="Plugin lists"
          className="inline-flex h-[28px] items-center rounded-full bg-foreground/[0.06] p-[3px] dark:bg-foreground/[0.08]"
        >
          <button
            type="button"
            role="tab"
            aria-selected={tab === "installed"}
            onClick={() => setTab("installed")}
            className={cn(
              "h-[22px] rounded-full px-3 text-[12px] text-foreground transition-colors",
              tab === "installed"
                ? "bg-foreground/[0.1] font-medium dark:bg-foreground/[0.16]"
                : "hover:bg-foreground/[0.05]",
            )}
          >
            Installed{installed.length > 0 ? ` (${installed.length})` : ""}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === "browse"}
            onClick={() => setTab("browse")}
            className={cn(
              "h-[22px] rounded-full px-3 text-[12px] text-foreground transition-colors",
              tab === "browse"
                ? "bg-foreground/[0.1] font-medium dark:bg-foreground/[0.16]"
                : "hover:bg-foreground/[0.05]",
            )}
          >
            Browse
          </button>
        </div>
      </div>

      {tab === "installed" ? (
        <div className="flex flex-col gap-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <p className="text-[12px] text-muted-foreground">
              Sandboxed extensions in <span className="font-mono text-[11.5px]">~/.config/simstim/plugins</span>.
            </p>
            <div className="flex items-center gap-1.5">
              <Button
                type="button"
                variant="outline"
                size="sm"
                className="h-7 text-[12px]"
                onClick={() => void handlePickLocalFolder(false)}
              >
                Install from folder...
              </Button>
              <Button
                type="button"
                variant="outline"
                size="sm"
                className="h-7 gap-1 text-[12px]"
                title="Symlink a local folder for live plugin development"
                onClick={() => void handlePickLocalFolder(true)}
              >
                <Link2 className="size-3" />
                Link dev
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                className="h-7 gap-1 px-2 text-[12px] text-muted-foreground"
                onClick={() => void handleOpenPluginsDir()}
              >
                <FolderOpen className="size-3.5" />
                Folder
              </Button>
            </div>
          </div>

          {error && <p role="alert" className="text-xs text-destructive">{error}</p>}

          {installed.length === 0 ? (
            <div className="flex flex-col items-start gap-2.5 rounded-[9px] border border-border bg-card/40 p-4">
              <div className="flex items-center gap-2 text-[13px] font-medium">
                <Puzzle className="size-4 text-muted-foreground" />
                No plugins installed
              </div>
              <p className="text-[12px] leading-[1.5] text-muted-foreground">
                Add tabs, side panels, transcript post-processors or webhooks without changing Simstim itself.
                Install a community plugin or drop your own folder into{" "}
                <span className="font-mono text-[11.5px]">~/.config/simstim/plugins/</span>.
              </p>
              <Button
                type="button"
                variant="outline"
                size="sm"
                className="h-7 text-[12px]"
                onClick={() => setTab("browse")}
              >
                Browse community plugins
              </Button>
            </div>
          ) : (
            <ul className="flex flex-col divide-y divide-border border-y border-border">
              {installed.map((item) => {
                const manifest = item.manifest;
                const chips = manifest ? describePluginPermissions(manifest.permissions) : [];
                const asksAudio = Boolean(manifest?.permissions.includes("audio:read"));
                const isBusy = busyId === item.id;
                const isConfiguring = configuringId === item.id;
                const isRemoving = confirmRemoveId === item.id;

                return (
                  <li key={item.id} className="flex flex-col gap-2 py-3.5">
                    <div className="flex items-start justify-between gap-4">
                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="text-[13.5px] font-medium">
                            {manifest?.name ?? item.id}
                          </span>
                          {manifest && (
                            <span className="text-[11px] tabular-nums text-muted-foreground">
                              v{manifest.version}
                            </span>
                          )}
                          <span className="rounded-full bg-foreground/[0.06] px-2 py-0.5 text-[10.5px] text-quiet-foreground">
                            {item.is_symlink
                              ? "Dev link"
                              : item.source === "catalog"
                                ? "Community"
                                : "Local"}
                          </span>
                          {manifest?.author && (
                            <span className="text-[11px] text-muted-foreground">
                              by {manifest.author}
                            </span>
                          )}
                        </div>
                        {manifest?.description && (
                          <p className="mt-0.5 text-[12px] leading-[1.45] text-muted-foreground">
                            {manifest.description}
                          </p>
                        )}
                        {item.error && (
                          <p role="alert" className="mt-1 text-[12px] text-destructive">
                            Manifest error: {item.error}
                          </p>
                        )}
                        {chips.length > 0 && (
                          <div className="mt-2 flex flex-wrap gap-1.5">
                            {chips.map((chip) => (
                              <span
                                key={chip.key}
                                className={cn(
                                  "inline-flex items-center rounded-[5px] border px-1.5 py-0.5 text-[10.5px]",
                                  chip.key === "audio:read" && !item.audio_granted
                                    ? "border-border text-muted-foreground line-through"
                                    : chip.sensitive
                                      ? "border-primary/30 bg-primary/[0.06] text-foreground"
                                      : "border-border text-muted-foreground",
                                )}
                              >
                                {chip.label}
                              </span>
                            ))}
                          </div>
                        )}
                      </div>

                      <Checkbox
                        variant="switch"
                        aria-label={`Enable ${manifest?.name ?? item.id}`}
                        checked={item.enabled}
                        disabled={isBusy || Boolean(item.error) || !manifest}
                        onCheckedChange={(c) => handleToggleEnabled(item, c === true)}
                      />
                    </div>

                    {asksAudio && manifest && (
                      <div className="flex items-center justify-between gap-3 rounded-[7px] bg-foreground/[0.03] px-3 py-2">
                        <div className="min-w-0">
                          <span className="text-[12px] font-medium">
                            Allow reading call audio
                          </span>
                          <p className="text-[11px] text-muted-foreground">
                            Grants read access to saved .m4a / .flac / .wav recordings.
                          </p>
                        </div>
                        <Checkbox
                          variant="switch"
                          aria-label={`Allow reading call audio for ${manifest.name}`}
                          checked={item.audio_granted}
                          disabled={isBusy}
                          onCheckedChange={(c) => handleToggleAudioGrant(item, c === true)}
                        />
                      </div>
                    )}

                    <div className="flex flex-wrap items-center gap-3 text-[11.5px] text-muted-foreground">
                      {manifest && manifest.settings.length > 0 && (
                        <button
                          type="button"
                          onClick={() =>
                            setConfiguringId((cur) => (cur === item.id ? null : item.id))
                          }
                          className="underline-offset-2 hover:text-foreground hover:underline"
                        >
                          {isConfiguring ? "Hide settings" : "Configure"}
                        </button>
                      )}
                      <button
                        type="button"
                        disabled={isBusy}
                        onClick={() => void handleReload(item.id)}
                        className="underline-offset-2 hover:text-foreground hover:underline disabled:opacity-50"
                      >
                        {reloadedId === item.id ? "Reloaded" : "Reload"}
                      </button>
                      <button
                        type="button"
                        onClick={() => void revealItemInDir(item.dir_path)}
                        className="underline-offset-2 hover:text-foreground hover:underline"
                      >
                        Show in Finder
                      </button>
                      <button
                        type="button"
                        disabled={isBusy}
                        onClick={() => {
                          setConfirmRemoveId((cur) => (cur === item.id ? null : item.id));
                          setDeletePluginData(false);
                        }}
                        className="text-destructive underline-offset-2 hover:underline disabled:opacity-50"
                      >
                        Remove
                      </button>
                    </div>

                    {isRemoving && (
                      <div className="mt-1 flex flex-col gap-2.5 rounded-[8px] border border-destructive/30 bg-destructive/[0.04] p-3">
                        <p className="text-[12px]">
                          Move <span className="font-medium">{manifest?.name ?? item.id}</span> to
                          the Trash? Files in your notes folder are never deleted.
                        </p>
                        <label className="flex items-center gap-2 text-[11.5px] text-muted-foreground">
                          <input
                            type="checkbox"
                            checked={deletePluginData}
                            onChange={(e) => setDeletePluginData(e.target.checked)}
                          />
                          Also delete saved plugin settings, storage and Keychain secrets
                        </label>
                        <div className="flex items-center gap-2">
                          <Button
                            type="button"
                            variant="destructive"
                            size="sm"
                            className="h-7 text-[12px]"
                            disabled={isBusy}
                            onClick={() => void handleConfirmRemove(item.id)}
                          >
                            Move to Trash
                          </Button>
                          <Button
                            type="button"
                            variant="ghost"
                            size="sm"
                            className="h-7 text-[12px]"
                            onClick={() => setConfirmRemoveId(null)}
                          >
                            Cancel
                          </Button>
                        </div>
                      </div>
                    )}

                    {isConfiguring && manifest && (
                      <PluginSettingsEditor
                        pluginId={item.id}
                        manifest={manifest}
                        onSaved={() => void refreshPlugins()}
                      />
                    )}
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      ) : (
        <div className="flex flex-col gap-3">
          <div className="flex items-center gap-2">
            <Input
              type="search"
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder="Search community plugins..."
              aria-label="Search community plugins"
              className="h-8 flex-1 text-[12.5px]"
            />
            <Button
              type="button"
              variant="outline"
              size="sm"
              className="h-8 gap-1.5 text-[12px]"
              disabled={catalogLoading}
              onClick={() => void loadCatalog()}
            >
              <RefreshCw className={cn("size-3.5", catalogLoading && "animate-spin")} />
              Refresh
            </Button>
          </div>

          <p className="text-[11.5px] text-muted-foreground">
            Community plugins from <span className="font-mono">pgrekovich/simstim/plugins</span>,
            verified by SHA-256 before installation.
          </p>

          {catalogError && (
            <p role="alert" className="text-xs text-destructive">
              {catalogError}
            </p>
          )}

          {catalogLoading && catalog === null ? (
            <p className="py-4 text-xs text-muted-foreground">Loading plugin catalog...</p>
          ) : filteredCatalog.length === 0 ? (
            <p className="py-4 text-xs text-muted-foreground">
              {searchQuery.trim() ? "No plugins match your search." : "No plugins listed in catalog."}
            </p>
          ) : (
            <ul className="flex flex-col divide-y divide-border border-y border-border">
              {filteredCatalog.map((entry) => {
                const chips = describePluginPermissions(entry.permissions);
                const isBusy = busyId === entry.id;
                const installedSame = entry.installed_version === entry.version;
                const hasUpdate =
                  Boolean(entry.installed_version) && entry.installed_version !== entry.version;

                return (
                  <li key={entry.id} className="flex items-start justify-between gap-4 py-3.5">
                    <div className="min-w-0 flex-1">
                      <div className="flex flex-wrap items-center gap-2">
                        <span className="text-[13.5px] font-medium">{entry.name}</span>
                        <span className="text-[11px] tabular-nums text-muted-foreground">
                          v{entry.version}
                        </span>
                        <span className="text-[11px] text-muted-foreground">
                          by {entry.author}
                        </span>
                        {entry.homepage && (
                          <button
                            type="button"
                            onClick={() => void openUrl(entry.homepage!)}
                            className="inline-flex items-center gap-0.5 text-[11px] text-muted-foreground hover:text-foreground"
                          >
                            Source
                            <ExternalLink className="size-2.5" />
                          </button>
                        )}
                      </div>
                      <p className="mt-0.5 text-[12px] leading-[1.45] text-muted-foreground">
                        {entry.description}
                      </p>
                      {!entry.compatible && entry.min_simstim_version && (
                        <p className="mt-1 text-[11.5px] text-destructive">
                          Requires Simstim v{entry.min_simstim_version} or newer.
                        </p>
                      )}
                      {chips.length > 0 && (
                        <div className="mt-2 flex flex-wrap gap-1.5">
                          {chips.map((chip) => (
                            <span
                              key={chip.key}
                              className={cn(
                                "inline-flex items-center rounded-[5px] border px-1.5 py-0.5 text-[10.5px]",
                                chip.sensitive
                                  ? "border-primary/30 bg-primary/[0.06] text-foreground"
                                  : "border-border text-muted-foreground",
                              )}
                            >
                              {chip.label}
                            </span>
                          ))}
                        </div>
                      )}
                    </div>

                    <Button
                      type="button"
                      variant={installedSame ? "outline" : "default"}
                      size="sm"
                      className="h-7 shrink-0 text-[12px]"
                      disabled={isBusy || installedSame || !entry.compatible}
                      onClick={() => handleClickInstallCatalog(entry)}
                    >
                      {isBusy
                        ? "Installing..."
                        : installedSame
                          ? "Installed"
                          : hasUpdate
                            ? `Update to v${entry.version}`
                            : "Install"}
                    </Button>
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      )}

      <Dialog open={audioPrompt !== null} onOpenChange={(o) => !o && setAudioPrompt(null)}>
        <DialogContent className="max-w-[440px]">
          <div className="flex flex-col gap-3">
            <div className="flex items-center gap-2">
              <ShieldAlert className="size-4 shrink-0 text-primary" />
              <DialogTitle className="text-[15px] font-semibold">
                Allow {promptName} to read call audio?
              </DialogTitle>
            </div>
            <p className="text-[12.5px] leading-[1.5] text-muted-foreground">
              This plugin requests permission to read your saved call audio files (.m4a, .flac,
              .wav). You can revoke this access at any time in Settings &gt; Plugins.
            </p>
            {audioConsent.hasNetwork && (
              <div
                role="alert"
                className="rounded-[8px] border border-destructive/30 bg-destructive/[0.06] p-3 text-[12px] leading-[1.45] text-foreground"
              >
                <span className="font-semibold">Network warning:</span> This plugin can also
                connect to <span className="font-mono">{audioConsent.networkLabel}</span> and
                could upload recorded call audio outside your Mac.
              </div>
            )}
            <div className="flex flex-wrap items-center justify-end gap-2 pt-1">
              <Button
                type="button"
                variant="ghost"
                size="sm"
                onClick={() => setAudioPrompt(null)}
              >
                Cancel
              </Button>
              {audioPrompt?.kind !== "grant-only" && (
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={() => {
                    const current = audioPrompt;
                    setAudioPrompt(null);
                    if (!current) return;
                    if (current.kind === "enable") {
                      void applyEnable(current.pluginId, true, false);
                    } else if (current.kind === "install-catalog") {
                      void applyInstallCatalog(current.entry, false);
                    }
                  }}
                >
                  {audioPrompt?.kind === "install-catalog"
                    ? "Install without audio"
                    : "Enable without audio"}
                </Button>
              )}
              <Button
                type="button"
                size="sm"
                onClick={() => {
                  const current = audioPrompt;
                  setAudioPrompt(null);
                  if (!current) return;
                  if (current.kind === "enable") {
                    void applyEnable(current.pluginId, true, true);
                  } else if (current.kind === "grant-only") {
                    void applyAudioGrant(current.pluginId, true);
                  } else if (current.kind === "install-catalog") {
                    void applyInstallCatalog(current.entry, true);
                  }
                }}
              >
                Allow audio access
              </Button>
            </div>
          </div>
        </DialogContent>
      </Dialog>
    </section>
  );
}
