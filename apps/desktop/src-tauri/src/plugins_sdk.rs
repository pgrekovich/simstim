//! Built-in stylesheet (`theme.css`) and ES module SDK (`v1.js`) served to
//! sandboxed plugin iframes through `simstim-plugin://`.

pub const SDK_THEME_CSS: &str = r#":root {
  color-scheme: light;
  --radius: 0.5rem;
  --font-ui: -apple-system, BlinkMacSystemFont, "SF Pro Text", "Helvetica Neue", "Segoe UI", sans-serif;
  --font-reading: -apple-system, BlinkMacSystemFont, "SF Pro Display", "Helvetica Neue", "Segoe UI", sans-serif;
  --font-machine: "SF Mono", ui-monospace, Menlo, Consolas, monospace;
  --background: #FFFFFF;
  --foreground: #1D1D1F;
  --card: #F5F5F7;
  --card-foreground: #1D1D1F;
  --popover: #FFFFFF;
  --popover-foreground: #1D1D1F;
  --primary: #007AFF;
  --primary-foreground: #FFFFFF;
  --secondary: #F2F2F7;
  --secondary-foreground: #1D1D1F;
  --muted: #F2F2F7;
  --muted-foreground: #6E6E73;
  --quiet-foreground: #3A3A3C;
  --accent: #E8E8ED;
  --accent-foreground: #1D1D1F;
  --destructive: #FF3B30;
  --success: #34C759;
  --loops-waiting: #FF9500;
  --loops-question: #AF52DE;
  --border: rgb(0 0 0 / 10%);
  --input: rgb(0 0 0 / 15%);
  --ring: rgb(0 122 255 / 45%);
  --voice-remote: #007AFF;
  --voice-remote-foreground: #0062CC;
  --sidebar: #ECECEC;
  --sidebar-foreground: #1D1D1F;
  --scrollbar-thumb: rgb(0 0 0 / 22%);
  --scrollbar-thumb-hover: rgb(0 0 0 / 38%);
}

html.dark {
  color-scheme: dark;
  --background: #1E1E1E;
  --foreground: #E8E8ED;
  --card: #2C2C2E;
  --card-foreground: #E8E8ED;
  --popover: #2C2C2E;
  --popover-foreground: #E8E8ED;
  --primary: #0A84FF;
  --primary-foreground: #FFFFFF;
  --secondary: #2C2C2E;
  --secondary-foreground: #E8E8ED;
  --muted: #2C2C2E;
  --muted-foreground: #98989D;
  --quiet-foreground: #AEAEB2;
  --accent: #3A3A3C;
  --accent-foreground: #E8E8ED;
  --destructive: #FF453A;
  --success: #30D158;
  --loops-waiting: #FF9F0A;
  --loops-question: #BF5AF2;
  --border: rgb(255 255 255 / 10%);
  --input: rgb(255 255 255 / 16%);
  --ring: rgb(10 132 255 / 50%);
  --voice-remote: #0A84FF;
  --voice-remote-foreground: #64A9FF;
  --sidebar: #262626;
  --sidebar-foreground: #E8E8ED;
  --scrollbar-thumb: rgb(255 255 255 / 24%);
  --scrollbar-thumb-hover: rgb(255 255 255 / 40%);
}

*, *::before, *::after {
  box-sizing: border-box;
}

html, body {
  margin: 0;
  padding: 0;
  background: transparent;
  color: var(--foreground);
  font-family: var(--font-ui);
  font-size: 13.5px;
  line-height: 1.5;
  -webkit-font-smoothing: antialiased;
}

::-webkit-scrollbar {
  width: 7px;
  height: 7px;
}

::-webkit-scrollbar-track {
  background: transparent;
}

::-webkit-scrollbar-thumb {
  background: var(--scrollbar-thumb);
  border-radius: 999px;
}

::-webkit-scrollbar-thumb:hover {
  background: var(--scrollbar-thumb-hover);
}

.sp-surface {
  padding: 16px 24px;
}

.sp-drawer {
  padding: 14px 16px;
}

.sp-card {
  background: var(--card);
  color: var(--card-foreground);
  border: 1px solid var(--border);
  border-radius: 9px;
  padding: 12px 14px;
}

.sp-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  height: 28px;
  padding: 0 12px;
  border-radius: 7px;
  border: 1px solid var(--border);
  background: var(--card);
  color: var(--foreground);
  font-family: var(--font-ui);
  font-size: 12.5px;
  font-weight: 500;
  cursor: pointer;
  transition: background 120ms ease, opacity 120ms ease;
}

.sp-btn:hover:not(:disabled) {
  background: var(--accent);
}

.sp-btn:disabled {
  opacity: 0.5;
  cursor: default;
}

.sp-btn-primary {
  background: var(--primary);
  color: var(--primary-foreground);
  border-color: transparent;
}

.sp-btn-primary:hover:not(:disabled) {
  opacity: 0.9;
  background: var(--primary);
}

.sp-input, .sp-textarea, .sp-select {
  width: 100%;
  border-radius: 7px;
  border: 1px solid var(--input);
  background: var(--background);
  color: var(--foreground);
  font-family: var(--font-ui);
  font-size: 13px;
  padding: 6px 10px;
  outline: none;
}

.sp-input:focus, .sp-textarea:focus, .sp-select:focus {
  box-shadow: 0 0 0 3px var(--ring);
  border-color: var(--primary);
}

.sp-badge {
  display: inline-flex;
  align-items: center;
  height: 20px;
  padding: 0 8px;
  border-radius: 999px;
  background: var(--muted);
  color: var(--quiet-foreground);
  font-size: 11px;
  font-weight: 500;
}

.sp-muted {
  color: var(--muted-foreground);
}

.sp-mono {
  font-family: var(--font-machine);
}
"#;

pub const SDK_V1_JS: &str = r#"const params = new URLSearchParams(window.location.search);
const instanceId = params.get("instance") || "";
const initialSlot = params.get("slot") || "background";
const initialViewId = params.get("view") || null;
const initialTheme = params.get("theme") === "dark" ? "dark" : "light";

function applyThemeClass(theme) {
  if (theme === "dark") {
    document.documentElement.classList.add("dark");
  } else {
    document.documentElement.classList.remove("dark");
  }
}

applyThemeClass(initialTheme);

const context = {
  pluginId: params.get("plugin") || "",
  slot: initialSlot,
  viewId: initialViewId,
  theme: initialTheme,
  activeCallPath: null,
  isRecording: false,
};

let nextReqId = 1;
const pendingRpc = new Map();
const contextListeners = new Set();
const settingsListeners = new Set();
const callUpdatedListeners = new Set();
const liveListeners = new Set();
const hookHandlers = new Map();
const actionHandlers = new Map();
let initResolve = null;
let initialized = false;
const readyPromise = new Promise((resolve) => {
  initResolve = resolve;
});

function postToHost(payload) {
  window.parent.postMessage({ simstimPlugin: 1, instanceId, ...payload }, "*");
}

function rpc(method, rpcParams = {}) {
  return new Promise((resolve, reject) => {
    const reqId = nextReqId++;
    pendingRpc.set(reqId, { resolve, reject });
    postToHost({ kind: "rpc", reqId, method, params: rpcParams });
  });
}

window.addEventListener("message", async (event) => {
  const data = event.data;
  if (!data || data.simstimPlugin !== 1) return;

  if (data.kind === "init") {
    Object.assign(context, data.context || {});
    applyThemeClass(context.theme);
    if (!initialized) {
      initialized = true;
      if (initResolve) initResolve(context);
    }
    for (const cb of contextListeners) {
      try { cb({ ...context }); } catch (err) { console.error(err); }
    }
    return;
  }

  if (data.kind === "rpc-result") {
    const entry = pendingRpc.get(data.reqId);
    if (!entry) return;
    pendingRpc.delete(data.reqId);
    if (data.ok) {
      entry.resolve(data.result);
    } else {
      const error = new Error(typeof data.error === "string" ? data.error : "Plugin RPC failed");
      entry.reject(error);
    }
    return;
  }

  if (data.kind === "event") {
    const { event: evName, payload, deliveryId } = data;
    if (evName === "context.changed") {
      Object.assign(context, payload || {});
      applyThemeClass(context.theme);
      for (const cb of contextListeners) {
        try { cb({ ...context }); } catch (err) { console.error(err); }
      }
      return;
    }
    if (evName === "settings.changed") {
      for (const cb of settingsListeners) {
        try { cb(payload || {}); } catch (err) { console.error(err); }
      }
      return;
    }
    if (evName === "call.updated") {
      for (const cb of callUpdatedListeners) {
        try { cb(payload); } catch (err) { console.error(err); }
      }
      return;
    }
    if (evName === "live.event") {
      for (const cb of liveListeners) {
        try { cb(payload); } catch (err) { console.error(err); }
      }
      return;
    }
    if (evName === "hook.run") {
      const handler = hookHandlers.get(payload?.hook);
      try {
        if (handler) {
          await handler(payload?.data || {});
        }
        if (deliveryId) postToHost({ kind: "event-ack", deliveryId, ok: true });
      } catch (err) {
        const message = err instanceof Error ? err.message : String(err);
        if (deliveryId) postToHost({ kind: "event-ack", deliveryId, ok: false, error: message });
      }
      return;
    }
    if (evName === "action.run") {
      const handler = actionHandlers.get(payload?.actionId);
      try {
        if (!handler) {
          throw new Error(`No handler registered for action '${payload?.actionId}'`);
        }
        await handler(payload?.data || {});
        if (deliveryId) postToHost({ kind: "event-ack", deliveryId, ok: true });
      } catch (err) {
        const message = err instanceof Error ? err.message : String(err);
        if (deliveryId) postToHost({ kind: "event-ack", deliveryId, ok: false, error: message });
      }
    }
  }
});

function syncLiveSubscription() {
  let interim = false;
  let activity = false;
  for (const entry of liveListeners) {
    if (entry.options?.interim) interim = true;
    if (entry.options?.activity) activity = true;
  }
  postToHost({
    kind: "live-subscribe",
    active: liveListeners.size > 0,
    interim,
    activity,
  });
}

export const simstim = {
  ready: () => readyPromise,
  get context() {
    return { ...context };
  },
  onContextChange(cb) {
    contextListeners.add(cb);
    return () => contextListeners.delete(cb);
  },
  settings: {
    getAll: () => rpc("settings.getAll"),
    onChange(cb) {
      settingsListeners.add(cb);
      return () => settingsListeners.delete(cb);
    },
  },
  storage: {
    get: (key) => rpc("storage.get", { key }),
    set: (key, value) => rpc("storage.set", { key, value }),
    delete: (key) => rpc("storage.delete", { key }),
    listKeys: () => rpc("storage.listKeys"),
  },
  secrets: {
    get: (key) => rpc("secrets.get", { key }),
    set: (key, value) => rpc("secrets.set", { key, value }),
    delete: (key) => rpc("secrets.delete", { key }),
  },
  calls: {
    list: () => rpc("calls.list"),
    search: (query) => rpc("calls.search", { query }),
    read: (path) => rpc("calls.read", { path }),
    getCurrent: () => rpc("calls.getCurrent"),
    create: (input = {}) => rpc("calls.create", { input }),
    update: (path, patch) => rpc("calls.update", { path, patch }),
    getAudio: (path) => rpc("calls.getAudio", { path }),
    onUpdated(cb) {
      callUpdatedListeners.add(cb);
      return () => callUpdatedListeners.delete(cb);
    },
  },
  live: {
    getState: () => rpc("live.getState"),
    subscribe(optionsOrCb, maybeCb) {
      const options = typeof optionsOrCb === "function" ? {} : (optionsOrCb || {});
      const cb = typeof optionsOrCb === "function" ? optionsOrCb : maybeCb;
      const wrapped = (ev) => {
        if (ev.type === "interim" && !options.interim) return;
        if (ev.type === "activity" && !options.activity) return;
        cb(ev);
      };
      wrapped.options = options;
      liveListeners.add(wrapped);
      syncLiveSubscription();
      return () => {
        liveListeners.delete(wrapped);
        syncLiveSubscription();
      };
    },
  },
  workspace: {
    listFiles: (subdir) => rpc("workspace.listFiles", { subdir: subdir ?? null }),
    readFile: (relPath) => rpc("workspace.readFile", { relPath }),
    writeFile: (relPath, content, opts = {}) =>
      rpc("workspace.writeFile", { relPath, content, expectedContent: opts.expectedContent ?? null }),
    deleteFile: (relPath) => rpc("workspace.deleteFile", { relPath }),
  },
  loops: {
    read: () => rpc("loops.read"),
    save: (body, expectedBody = null) => rpc("loops.save", { body, expectedBody }),
  },
  http: {
    fetch: (url, init = {}) => rpc("http.fetch", { url, init }),
  },
  ai: {
    complete: (request) => rpc("ai.complete", typeof request === "string" ? { prompt: request } : request),
  },
  ui: {
    openCall: (path, opts = {}) => rpc("ui.openCall", { path, ...opts }),
    seekAudio: (offsetSecs) => rpc("ui.seekAudio", { offsetSecs }),
    copyText: (text) => rpc("ui.copyText", { text }),
    notify: (message, kind = "info") => rpc("ui.notify", { message, kind }),
    setBadge: (viewId, badge) => rpc("ui.setBadge", { viewId, badge }),
    openExternal: (url) => rpc("ui.openExternal", { url }),
  },
  hooks: {
    on(event, handler) {
      hookHandlers.set(event, handler);
    },
  },
  actions: {
    on(actionId, handler) {
      actionHandlers.set(actionId, handler);
    },
  },
};

window.simstim = simstim;

// The host delivers hooks and actions as soon as it sees "ready", so wait until
// every deferred module script has run and registered its handlers.
let readyPosted = false;
function postReady() {
  if (readyPosted) return;
  readyPosted = true;
  postToHost({ kind: "ready" });
}
if (document.readyState === "complete") {
  postReady();
} else {
  document.addEventListener("DOMContentLoaded", postReady);
  window.addEventListener("load", postReady);
}
"#;
