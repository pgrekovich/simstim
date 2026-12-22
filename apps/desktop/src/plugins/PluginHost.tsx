import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import type { HearingStatus } from "@/lib/ipc";
import {
  pluginAiComplete,
  pluginCallsCreate,
  pluginCallsGetAudio,
  pluginCallsList,
  pluginCallsRead,
  pluginCallsSearch,
  pluginCallsUpdate,
  pluginGetRuntimeSettings,
  pluginHookComplete,
  pluginHttpFetch,
  pluginLoopsRead,
  pluginLoopsSave,
  pluginSecretDelete,
  pluginSecretGet,
  pluginSecretSet,
  pluginsList,
  pluginStorageDelete,
  pluginStorageGet,
  pluginStorageListKeys,
  pluginStorageSet,
  pluginWorkspaceDelete,
  pluginWorkspaceList,
  pluginWorkspaceRead,
  pluginWorkspaceWrite,
  type InstalledPluginInfo,
  type PluginActionSpec,
  type PluginCallCreateInput,
  type PluginCallPatch,
  type PluginHookEventPayload,
  type PluginHttpRequest,
  type PluginManifest,
  type PluginViewSpec,
  type SessionUpdatedPayload,
} from "@/lib/pluginsIpc";
import { PluginFrame } from "@/plugins/PluginFrame";

export type PluginSlotKind =
  | "session.tab"
  | "session.drawer"
  | "sidebar.view"
  | "background";

export interface EnabledPluginEntry extends InstalledPluginInfo {
  manifest: PluginManifest;
}

export interface ResolvedPluginView {
  key: string;
  pluginId: string;
  pluginName: string;
  entry: string;
  view: PluginViewSpec;
}

export interface ResolvedPluginAction {
  key: string;
  pluginId: string;
  pluginName: string;
  entry: string;
  action: PluginActionSpec;
}

export interface LiveRecordingSnapshot {
  recording: boolean;
  path: string | null;
  startedAtMs: number | null;
  lines: string[];
  interimMe: string;
  interimThem: string;
  hearing: HearingStatus | null;
}

export interface FrameRegistration {
  instanceId: string;
  pluginId: string;
  slot: PluginSlotKind;
  viewId: string | null;
  getWindow: () => Window | null;
}

interface InternalFrameRecord extends FrameRegistration {
  ready: boolean;
  readyResolvers: Array<() => void>;
  liveSub: {
    active: boolean;
    interim: boolean;
    activity: boolean;
  };
}

interface PluginHostContextValue {
  installedPlugins: InstalledPluginInfo[];
  enabledPlugins: EnabledPluginEntry[];
  tabViews: ResolvedPluginView[];
  drawerViews: ResolvedPluginView[];
  sidebarViews: ResolvedPluginView[];
  sessionActions: ResolvedPluginAction[];
  badges: Record<string, string | number | null>;
  reloadEpochs: Record<string, number>;
  resolvedTheme: "light" | "dark";
  runningActionLabel: string | null;
  refreshPlugins: () => Promise<void>;
  reloadPlugin: (pluginId: string) => Promise<void>;
  runSessionAction: (pluginId: string, actionId: string, callPath: string) => Promise<void>;
  registerFrame: (reg: FrameRegistration) => () => void;
}

const MAX_RPC_PAYLOAD_CHARS = 16 * 1024 * 1024;
const INTERIM_COALESCE_MS = 250;
const RUNNER_IDLE_MS = 30_000;

const NOOP_CONTEXT: PluginHostContextValue = {
  installedPlugins: [],
  enabledPlugins: [],
  tabViews: [],
  drawerViews: [],
  sidebarViews: [],
  sessionActions: [],
  badges: {},
  reloadEpochs: {},
  resolvedTheme: "light",
  runningActionLabel: null,
  refreshPlugins: async () => {},
  reloadPlugin: async () => {},
  runSessionAction: async () => {},
  registerFrame: () => () => {},
};

const PluginHostContext = createContext<PluginHostContextValue>(NOOP_CONTEXT);

export function usePluginHost(): PluginHostContextValue {
  return useContext(PluginHostContext);
}

function currentDocumentTheme(): "light" | "dark" {
  if (typeof document === "undefined") return "light";
  return document.documentElement.classList.contains("dark") ? "dark" : "light";
}

interface PluginHostProviderProps {
  activeCallPath: string | null;
  liveState: LiveRecordingSnapshot;
  onOpenCall: (
    path: string,
    opts?: { timestamp?: string; tab?: "notes" | "summary" | "transcript" },
  ) => void;
  onSeekAudio: (offsetSecs: number) => void;
  onNotify: (message: string, kind?: "info" | "error") => void;
  children: ReactNode;
}

export function PluginHostProvider({
  activeCallPath,
  liveState,
  onOpenCall,
  onSeekAudio,
  onNotify,
  children,
}: PluginHostProviderProps) {
  const [installedPlugins, setInstalledPlugins] = useState<InstalledPluginInfo[]>([]);
  const [badges, setBadges] = useState<Record<string, string | number | null>>({});
  const [reloadEpochs, setReloadEpochs] = useState<Record<string, number>>({});
  const [resolvedTheme, setResolvedTheme] = useState<"light" | "dark">(currentDocumentTheme);
  const [activeRunners, setActiveRunners] = useState<Set<string>>(() => new Set());
  const [runningActionLabel, setRunningActionLabel] = useState<string | null>(null);

  const framesRef = useRef<Map<string, InternalFrameRecord>>(new Map());
  const pendingDeliveriesRef = useRef<
    Map<string, { resolve: () => void; reject: (err: Error) => void }>
  >(new Map());
  const runnerIdleTimersRef = useRef<Map<string, number>>(new Map());
  const runnerBusyCountsRef = useRef<Map<string, number>>(new Map());
  const nextDeliveryIdRef = useRef(1);

  const latestRef = useRef({
    activeCallPath,
    liveState,
    resolvedTheme,
    enabledMap: new Map<string, EnabledPluginEntry>(),
    onOpenCall,
    onSeekAudio,
    onNotify,
  });

  const enabledPlugins = useMemo<EnabledPluginEntry[]>(
    () =>
      installedPlugins.filter(
        (p): p is EnabledPluginEntry => p.enabled && p.manifest !== null && !p.error,
      ),
    [installedPlugins],
  );

  useEffect(() => {
    const map = new Map<string, EnabledPluginEntry>();
    for (const p of enabledPlugins) map.set(p.id, p);
    latestRef.current = {
      activeCallPath,
      liveState,
      resolvedTheme,
      enabledMap: map,
      onOpenCall,
      onSeekAudio,
      onNotify,
    };
  }, [activeCallPath, enabledPlugins, liveState, onNotify, onOpenCall, onSeekAudio, resolvedTheme]);

  const refreshPlugins = useCallback(async () => {
    try {
      const list = await pluginsList();
      setInstalledPlugins(list);
    } catch {
      // Non-fatal: core recording works without plugins.
    }
  }, []);

  const reloadPlugin = useCallback(
    async (pluginId: string) => {
      await refreshPlugins();
      setReloadEpochs((prev) => ({ ...prev, [pluginId]: (prev[pluginId] ?? 0) + 1 }));
    },
    [refreshPlugins],
  );

  useEffect(() => {
    void refreshPlugins();
    const unlisten = listen("plugins-changed", () => {
      void refreshPlugins();
    });
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, [refreshPlugins]);

  // Observe root `.dark` class mutations so plugin iframes re-theme live.
  useEffect(() => {
    if (typeof document === "undefined" || typeof MutationObserver === "undefined") return;
    const sync = () => setResolvedTheme(currentDocumentTheme());
    sync();
    const obs = new MutationObserver(sync);
    obs.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["class"],
    });
    return () => obs.disconnect();
  }, []);

  const postToRecord = useCallback((record: InternalFrameRecord, message: Record<string, unknown>) => {
    const win = record.getWindow();
    if (!win) return;
    win.postMessage({ simstimPlugin: 1, instanceId: record.instanceId, ...message }, "*");
  }, []);

  // Push context updates (theme, active call, recording flag) to all ready plugin frames.
  useEffect(() => {
    for (const record of framesRef.current.values()) {
      if (!record.ready) continue;
      postToRecord(record, {
        kind: "event",
        event: "context.changed",
        payload: {
          theme: resolvedTheme,
          activeCallPath,
          isRecording: liveState.recording,
        },
      });
    }
  }, [activeCallPath, liveState.recording, postToRecord, resolvedTheme]);

  // Forward plugin settings updates to open frames of that plugin.
  useEffect(() => {
    const unlisten = listen<{ pluginId: string; values: Record<string, unknown> }>(
      "plugin-settings-changed",
      (ev) => {
        const { pluginId, values } = ev.payload;
        for (const record of framesRef.current.values()) {
          if (record.ready && record.pluginId === pluginId) {
            postToRecord(record, {
              kind: "event",
              event: "settings.changed",
              payload: values,
            });
          }
        }
      },
    );
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, [postToRecord]);

  // Forward call update notifications across frames.
  useEffect(() => {
    const unlisten = listen<SessionUpdatedPayload>("session-updated", (ev) => {
      for (const record of framesRef.current.values()) {
        if (!record.ready) continue;
        const plugin = latestRef.current.enabledMap.get(record.pluginId);
        if (!plugin?.manifest.permissions.includes("calls:read")) continue;
        postToRecord(record, {
          kind: "event",
          event: "call.updated",
          payload: {
            path: ev.payload.path,
            fields: ev.payload.fields,
            sourcePluginId: ev.payload.source_plugin_id,
          },
        });
      }
    });
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, [postToRecord]);

  // Forward live recording state transitions and finalized lines immediately.
  const prevRecordingRef = useRef<{ recording: boolean; path: string | null; lineCount: number }>({
    recording: false,
    path: null,
    lineCount: 0,
  });
  useEffect(() => {
    const prev = prevRecordingRef.current;
    const broadcastLive = (payload: Record<string, unknown>) => {
      for (const record of framesRef.current.values()) {
        if (!record.ready || !record.liveSub.active) continue;
        const plugin = latestRef.current.enabledMap.get(record.pluginId);
        if (!plugin?.manifest.permissions.includes("live:read")) continue;
        postToRecord(record, {
          kind: "event",
          event: "live.event",
          payload,
        });
      }
    };

    if (!prev.recording && liveState.recording && liveState.path) {
      broadcastLive({
        type: "started",
        path: liveState.path,
        startedAtMs: liveState.startedAtMs ?? Date.now(),
      });
      prevRecordingRef.current = {
        recording: true,
        path: liveState.path,
        lineCount: 0,
      };
    }

    if (liveState.recording && liveState.path) {
      const startIdx = prev.path === liveState.path ? prev.lineCount : 0;
      for (let i = startIdx; i < liveState.lines.length; i += 1) {
        broadcastLive({
          type: "line",
          path: liveState.path,
          line: liveState.lines[i],
        });
      }
      prevRecordingRef.current = {
        recording: true,
        path: liveState.path,
        lineCount: liveState.lines.length,
      };
    } else if (prev.recording && !liveState.recording) {
      if (prev.path) {
        broadcastLive({ type: "stopped", path: prev.path });
      }
      prevRecordingRef.current = { recording: false, path: null, lineCount: 0 };
    }
  }, [liveState.lines, liveState.path, liveState.recording, liveState.startedAtMs, postToRecord]);

  // Coalesce high-frequency interim speech drafts to at most once every 250 ms.
  const interimTimerRef = useRef<number | null>(null);
  const latestInterimRef = useRef({ me: "", them: "" });
  useEffect(() => {
    latestInterimRef.current = { me: liveState.interimMe, them: liveState.interimThem };
    if (!liveState.recording) return;
    if (interimTimerRef.current !== null) return;
    interimTimerRef.current = window.setTimeout(() => {
      interimTimerRef.current = null;
      const snap = latestInterimRef.current;
      for (const record of framesRef.current.values()) {
        if (!record.ready || !record.liveSub.active || !record.liveSub.interim) continue;
        const plugin = latestRef.current.enabledMap.get(record.pluginId);
        if (!plugin?.manifest.permissions.includes("live:read")) continue;
        postToRecord(record, {
          kind: "event",
          event: "live.event",
          payload: { type: "interim", me: snap.me, them: snap.them },
        });
      }
    }, INTERIM_COALESCE_MS);
  }, [liveState.interimMe, liveState.interimThem, liveState.recording, postToRecord]);

  useEffect(
    () => () => {
      if (interimTimerRef.current !== null) window.clearTimeout(interimTimerRef.current);
      for (const t of runnerIdleTimersRef.current.values()) window.clearTimeout(t);
    },
    [],
  );

  // Forward 1 Hz hearing readout to frames that opted into `activity: true`.
  useEffect(() => {
    if (!liveState.recording || !liveState.hearing) return;
    const h = liveState.hearing;
    for (const record of framesRef.current.values()) {
      if (!record.ready || !record.liveSub.active || !record.liveSub.activity) continue;
      const plugin = latestRef.current.enabledMap.get(record.pluginId);
      if (!plugin?.manifest.permissions.includes("live:read")) continue;
      postToRecord(record, {
        kind: "event",
        event: "live.event",
        payload: {
          type: "activity",
          meSilentMs: h.me_silent_ms,
          themSilentMs: h.them_silent_ms,
          mic: h.mic,
        },
      });
    }
  }, [liveState.hearing, liveState.recording, postToRecord]);

  const registerFrame = useCallback((reg: FrameRegistration) => {
    const existing = framesRef.current.get(reg.instanceId);
    if (!existing) {
      framesRef.current.set(reg.instanceId, {
        ...reg,
        ready: false,
        readyResolvers: [],
        liveSub: { active: false, interim: false, activity: false },
      });
    }
    return () => {
      framesRef.current.delete(reg.instanceId);
    };
  }, []);

  const findFrameBySource = useCallback((source: MessageEventSource | null): InternalFrameRecord | null => {
    if (!source) return null;
    for (const record of framesRef.current.values()) {
      if (record.getWindow() === source) return record;
    }
    return null;
  }, []);

  const handleRpc = useCallback(
    async (pluginId: string, method: string, params: Record<string, unknown>): Promise<unknown> => {
      const latest = latestRef.current;
      const plugin = latest.enabledMap.get(pluginId);
      if (!plugin) throw new Error(`Plugin '${pluginId}' is disabled`);

      switch (method) {
        case "settings.getAll":
          return pluginGetRuntimeSettings(pluginId);
        case "storage.get":
          return pluginStorageGet(pluginId, String(params.key ?? ""));
        case "storage.set":
          await pluginStorageSet(pluginId, String(params.key ?? ""), params.value ?? null);
          return null;
        case "storage.delete":
          await pluginStorageDelete(pluginId, String(params.key ?? ""));
          return null;
        case "storage.listKeys":
          return pluginStorageListKeys(pluginId);
        case "secrets.get":
          return pluginSecretGet(pluginId, String(params.key ?? ""));
        case "secrets.set":
          await pluginSecretSet(pluginId, String(params.key ?? ""), String(params.value ?? ""));
          return null;
        case "secrets.delete":
          await pluginSecretDelete(pluginId, String(params.key ?? ""));
          return null;
        case "calls.list":
          return pluginCallsList(pluginId);
        case "calls.search":
          return pluginCallsSearch(pluginId, String(params.query ?? ""));
        case "calls.read": {
          const path = String(params.path ?? "");
          const data = await pluginCallsRead(pluginId, path);
          if (latest.liveState.recording && latest.liveState.path === data.path) {
            return {
              ...data,
              transcript: latest.liveState.lines.join("\n") || data.transcript,
            };
          }
          return data;
        }
        case "calls.getCurrent": {
          if (!latest.activeCallPath) return null;
          const data = await pluginCallsRead(pluginId, latest.activeCallPath);
          if (latest.liveState.recording && latest.liveState.path === data.path) {
            return {
              ...data,
              transcript: latest.liveState.lines.join("\n") || data.transcript,
            };
          }
          return data;
        }
        case "calls.create":
          return pluginCallsCreate(pluginId, (params.input ?? {}) as PluginCallCreateInput);
        case "calls.update":
          return pluginCallsUpdate(
            pluginId,
            String(params.path ?? ""),
            (params.patch ?? {}) as PluginCallPatch,
          );
        case "calls.getAudio":
          return pluginCallsGetAudio(pluginId, String(params.path ?? ""));
        case "live.getState": {
          if (!plugin.manifest.permissions.includes("live:read")) {
            throw new Error(`ERR_PERMISSION_DENIED: plugin '${pluginId}' does not declare 'live:read'`);
          }
          const ls = latest.liveState;
          return {
            recording: ls.recording,
            path: ls.path,
            startedAtMs: ls.startedAtMs,
            lines: ls.lines,
            interimMe: ls.interimMe,
            interimThem: ls.interimThem,
            hearing: ls.hearing
              ? {
                  meSilentMs: ls.hearing.me_silent_ms,
                  themSilentMs: ls.hearing.them_silent_ms,
                  mic: ls.hearing.mic,
                }
              : null,
          };
        }
        case "workspace.listFiles":
          return pluginWorkspaceList(
            pluginId,
            typeof params.subdir === "string" ? params.subdir : null,
          );
        case "workspace.readFile":
          return pluginWorkspaceRead(pluginId, String(params.relPath ?? ""));
        case "workspace.writeFile":
          await pluginWorkspaceWrite(
            pluginId,
            String(params.relPath ?? ""),
            String(params.content ?? ""),
            typeof params.expectedContent === "string" ? params.expectedContent : null,
          );
          return null;
        case "workspace.deleteFile":
          await pluginWorkspaceDelete(pluginId, String(params.relPath ?? ""));
          return null;
        case "loops.read":
          return pluginLoopsRead(pluginId);
        case "loops.save":
          return pluginLoopsSave(
            pluginId,
            String(params.body ?? ""),
            typeof params.expectedBody === "string" ? params.expectedBody : null,
          );
        case "http.fetch":
          return pluginHttpFetch(
            pluginId,
            String(params.url ?? ""),
            (params.init ?? {}) as PluginHttpRequest,
          );
        case "ai.complete":
          return pluginAiComplete(
            pluginId,
            String(params.prompt ?? ""),
            typeof params.system === "string" ? params.system : undefined,
          );
        case "ui.openCall": {
          const path = String(params.path ?? "");
          if (!path) throw new Error("path is required");
          latest.onOpenCall(path, {
            timestamp: typeof params.timestamp === "string" ? params.timestamp : undefined,
            tab:
              params.tab === "notes" || params.tab === "summary" || params.tab === "transcript"
                ? params.tab
                : undefined,
          });
          return null;
        }
        case "ui.seekAudio": {
          const secs = Number(params.offsetSecs);
          if (!Number.isFinite(secs) || secs < 0) throw new Error("offsetSecs must be a non-negative number");
          latest.onSeekAudio(secs);
          return null;
        }
        case "ui.copyText": {
          await navigator.clipboard?.writeText(String(params.text ?? ""));
          return null;
        }
        case "ui.notify": {
          const msg = String(params.message ?? "").trim();
          if (msg) {
            latest.onNotify(msg, params.kind === "error" ? "error" : "info");
          }
          return null;
        }
        case "ui.setBadge": {
          const viewId = String(params.viewId ?? "");
          const rawBadge = params.badge;
          const badge =
            typeof rawBadge === "number" || typeof rawBadge === "string" ? rawBadge : null;
          setBadges((prev) => ({ ...prev, [`${pluginId}:${viewId}`]: badge }));
          return null;
        }
        case "ui.openExternal": {
          const rawUrl = String(params.url ?? "");
          let parsed: URL;
          try {
            parsed = new URL(rawUrl);
          } catch {
            throw new Error("Invalid URL");
          }
          if (parsed.protocol !== "https:" && parsed.protocol !== "mailto:") {
            throw new Error("Only https:// and mailto: links can be opened externally");
          }
          await openUrl(parsed.toString());
          return null;
        }
        default:
          throw new Error(`Unknown SDK method '${method}'`);
      }
    },
    [],
  );

  // Main `postMessage` bridge for all sandboxed plugin iframes.
  useEffect(() => {
    function onMessage(event: MessageEvent) {
      const data = event.data;
      if (!data || typeof data !== "object" || data.simstimPlugin !== 1) return;
      const frame = findFrameBySource(event.source);
      if (!frame || data.instanceId !== frame.instanceId) return;

      let serializedLength = 0;
      try {
        serializedLength = JSON.stringify(data).length;
      } catch {
        return;
      }
      if (serializedLength > MAX_RPC_PAYLOAD_CHARS) {
        if (data.kind === "rpc" && typeof data.reqId === "number") {
          postToRecord(frame, {
            kind: "rpc-result",
            reqId: data.reqId,
            ok: false,
            error: "RPC payload exceeds 16 MB limit",
          });
        }
        return;
      }

      if (data.kind === "ready") {
        frame.ready = true;
        const latest = latestRef.current;
        postToRecord(frame, {
          kind: "init",
          context: {
            pluginId: frame.pluginId,
            slot: frame.slot,
            viewId: frame.viewId,
            theme: latest.resolvedTheme,
            activeCallPath: latest.activeCallPath,
            isRecording: latest.liveState.recording,
          },
        });
        const resolvers = frame.readyResolvers.splice(0);
        for (const resolve of resolvers) resolve();
        return;
      }

      if (data.kind === "live-subscribe") {
        const plugin = latestRef.current.enabledMap.get(frame.pluginId);
        if (!plugin?.manifest.permissions.includes("live:read")) return;
        frame.liveSub = {
          active: Boolean(data.active),
          interim: Boolean(data.interim),
          activity: Boolean(data.activity),
        };
        return;
      }

      if (data.kind === "event-ack" && typeof data.deliveryId === "string") {
        const pending = pendingDeliveriesRef.current.get(data.deliveryId);
        if (!pending) return;
        pendingDeliveriesRef.current.delete(data.deliveryId);
        if (data.ok) pending.resolve();
        else pending.reject(new Error(typeof data.error === "string" ? data.error : "Plugin handler failed"));
        return;
      }

      if (data.kind === "rpc" && typeof data.reqId === "number" && typeof data.method === "string") {
        const reqId = data.reqId;
        const params =
          data.params && typeof data.params === "object"
            ? (data.params as Record<string, unknown>)
            : {};
        void handleRpc(frame.pluginId, data.method, params)
          .then((result) => {
            postToRecord(frame, { kind: "rpc-result", reqId, ok: true, result });
          })
          .catch((err) => {
            const error = err instanceof Error ? err.message : String(err);
            postToRecord(frame, { kind: "rpc-result", reqId, ok: false, error });
          });
      }
    }

    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [findFrameBySource, handleRpc, postToRecord]);

  // Background runner lifecycle: mounts hidden `<PluginFrame slot="background">` on demand.
  const ensureBackgroundFrame = useCallback(
    async (pluginId: string): Promise<InternalFrameRecord> => {
      const existingTimer = runnerIdleTimersRef.current.get(pluginId);
      if (existingTimer !== undefined) {
        window.clearTimeout(existingTimer);
        runnerIdleTimersRef.current.delete(pluginId);
      }

      setActiveRunners((prev) => {
        if (prev.has(pluginId)) return prev;
        const next = new Set(prev);
        next.add(pluginId);
        return next;
      });

      const deadline = Date.now() + 10_000;
      while (Date.now() < deadline) {
        for (const record of framesRef.current.values()) {
          if (record.pluginId === pluginId && record.slot === "background") {
            if (record.ready) return record;
            await new Promise<void>((resolve) => {
              record.readyResolvers.push(resolve);
              window.setTimeout(resolve, 5_000);
            });
            if (record.ready) return record;
            throw new Error("the plugin did not load; check that it imports the Simstim SDK");
          }
        }
        await new Promise((r) => window.setTimeout(r, 25));
      }
      throw new Error(`Background runner for plugin '${pluginId}' timed out while starting`);
    },
    [],
  );

  const releaseBackgroundRunner = useCallback((pluginId: string) => {
    const busy = Math.max(0, (runnerBusyCountsRef.current.get(pluginId) ?? 1) - 1);
    runnerBusyCountsRef.current.set(pluginId, busy);
    if (busy > 0) return;

    const prevTimer = runnerIdleTimersRef.current.get(pluginId);
    if (prevTimer !== undefined) window.clearTimeout(prevTimer);
    const timer = window.setTimeout(() => {
      runnerIdleTimersRef.current.delete(pluginId);
      if ((runnerBusyCountsRef.current.get(pluginId) ?? 0) > 0) return;
      setActiveRunners((prev) => {
        if (!prev.has(pluginId)) return prev;
        const next = new Set(prev);
        next.delete(pluginId);
        return next;
      });
    }, RUNNER_IDLE_MS);
    runnerIdleTimersRef.current.set(pluginId, timer);
  }, []);

  const dispatchFrameEventWithAck = useCallback(
    async (
      pluginId: string,
      eventName: "hook.run" | "action.run",
      payload: Record<string, unknown>,
      // Matches the longest wait in Rust: AI completions and audio uploads.
      timeoutMs = 600_000,
    ) => {
      runnerBusyCountsRef.current.set(
        pluginId,
        (runnerBusyCountsRef.current.get(pluginId) ?? 0) + 1,
      );
      try {
        const frame = await ensureBackgroundFrame(pluginId);
        const deliveryId = `d-${nextDeliveryIdRef.current++}`;
        await new Promise<void>((resolve, reject) => {
          const timer = window.setTimeout(() => {
            pendingDeliveriesRef.current.delete(deliveryId);
            reject(new Error(`Plugin '${pluginId}' timed out`));
          }, timeoutMs);
          pendingDeliveriesRef.current.set(deliveryId, {
            resolve: () => {
              window.clearTimeout(timer);
              resolve();
            },
            reject: (err) => {
              window.clearTimeout(timer);
              reject(err);
            },
          });
          postToRecord(frame, {
            kind: "event",
            event: eventName,
            deliveryId,
            payload,
          });
        });
      } finally {
        releaseBackgroundRunner(pluginId);
      }
    },
    [ensureBackgroundFrame, postToRecord, releaseBackgroundRunner],
  );

  // Listen to backend lifecycle hooks (`on_recording_started`, `on_recording_stopped`,
  // `on_transcript_ready`, `on_summary_ready`) and execute sequentially.
  useEffect(() => {
    const unlisten = listen<PluginHookEventPayload>("plugin-lifecycle-hook", (ev) => {
      const { delivery_id, plugin_ids, hook, path } = ev.payload;
      void (async () => {
        try {
          for (const pluginId of plugin_ids) {
            const plugin = latestRef.current.enabledMap.get(pluginId);
            if (!plugin) continue;
            try {
              await dispatchFrameEventWithAck(
                pluginId,
                "hook.run",
                { hook, data: { path } },
              );
            } catch (err) {
              const msg = err instanceof Error ? err.message : String(err);
              latestRef.current.onNotify(`${plugin.manifest.name}: ${msg}`, "error");
            }
          }
        } finally {
          if (delivery_id) {
            await pluginHookComplete(delivery_id).catch(() => {});
          }
        }
      })();
    });
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, [dispatchFrameEventWithAck]);

  const runSessionAction = useCallback(
    async (pluginId: string, actionId: string, callPath: string) => {
      const plugin = latestRef.current.enabledMap.get(pluginId);
      if (!plugin) return;
      const action = plugin.manifest.actions.find((a) => a.id === actionId);
      setRunningActionLabel(action?.title ?? plugin.manifest.name);
      try {
        await dispatchFrameEventWithAck(pluginId, "action.run", {
          actionId,
          data: { path: callPath },
        });
      } catch (err) {
        const msg = err instanceof Error ? err.message : String(err);
        latestRef.current.onNotify(`${plugin.manifest.name}: ${msg}`, "error");
      } finally {
        setRunningActionLabel(null);
      }
    },
    [dispatchFrameEventWithAck],
  );

  const { tabViews, drawerViews, sidebarViews, sessionActions } = useMemo(() => {
    const tabs: ResolvedPluginView[] = [];
    const drawers: ResolvedPluginView[] = [];
    const sidebars: ResolvedPluginView[] = [];
    const actions: ResolvedPluginAction[] = [];

    for (const p of enabledPlugins) {
      for (const view of p.manifest.views) {
        const item: ResolvedPluginView = {
          key: `${p.id}:${view.id}`,
          pluginId: p.id,
          pluginName: p.manifest.name,
          entry: p.manifest.entry,
          view,
        };
        if (view.slot === "session.tab") tabs.push(item);
        else if (view.slot === "session.drawer") drawers.push(item);
        else if (view.slot === "sidebar.view") sidebars.push(item);
      }
      for (const action of p.manifest.actions) {
        actions.push({
          key: `${p.id}:${action.id}`,
          pluginId: p.id,
          pluginName: p.manifest.name,
          entry: p.manifest.background_entry || p.manifest.entry,
          action,
        });
      }
    }
    return {
      tabViews: tabs,
      drawerViews: drawers,
      sidebarViews: sidebars,
      sessionActions: actions,
    };
  }, [enabledPlugins]);

  const backgroundRunnerEntries = useMemo(
    () => enabledPlugins.filter((p) => activeRunners.has(p.id)),
    [activeRunners, enabledPlugins],
  );

  const value = useMemo<PluginHostContextValue>(
    () => ({
      installedPlugins,
      enabledPlugins,
      tabViews,
      drawerViews,
      sidebarViews,
      sessionActions,
      badges,
      reloadEpochs,
      resolvedTheme,
      runningActionLabel,
      refreshPlugins,
      reloadPlugin,
      runSessionAction,
      registerFrame,
    }),
    [
      badges,
      drawerViews,
      enabledPlugins,
      installedPlugins,
      refreshPlugins,
      registerFrame,
      reloadEpochs,
      reloadPlugin,
      resolvedTheme,
      runSessionAction,
      runningActionLabel,
      sessionActions,
      sidebarViews,
      tabViews,
    ],
  );

  return (
    <PluginHostContext.Provider value={value}>
      {children}
      {backgroundRunnerEntries.length > 0 && (
        <div hidden aria-hidden="true" data-testid="plugin-background-runners">
          {backgroundRunnerEntries.map((p) => (
            <PluginFrame
              key={`bg:${p.id}`}
              pluginId={p.id}
              entry={p.manifest.background_entry || p.manifest.entry}
              slot="background"
              viewId={null}
              title={`${p.manifest.name} background worker`}
            />
          ))}
        </div>
      )}
    </PluginHostContext.Provider>
  );
}
