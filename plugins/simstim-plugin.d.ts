/**
 * TypeScript definitions for the Simstim Plugin SDK (`simstim-plugin://sdk/v1.js`).
 * Point your editor, Claude Code or Codex at this file and `docs/plugins.md` when
 * building a Simstim plugin.
 */

export type SimstimSlot =
  | "session.tab"
  | "session.drawer"
  | "sidebar.view"
  | "background";

export interface SimstimContext {
  pluginId: string;
  slot: SimstimSlot;
  viewId: string | null;
  theme: "light" | "dark";
  activeCallPath: string | null;
  isRecording: boolean;
}

export interface CallMeta {
  path: string;
  title: string;
  date: string;
  duration_secs: number | null;
}

export interface CallSearchSnippet {
  section: "title" | "notes" | "transcript";
  text: string;
}

export interface CallSearchHit extends CallMeta {
  snippets: CallSearchSnippet[];
  total_matches: number;
}

export interface CallData {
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

export interface CallCreateInput {
  title?: string;
  date?: string;
  people?: string[];
  frontmatter?: Record<string, string>;
  notes?: string;
  summary?: string;
  transcript?: string;
}

export interface CallPatch {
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

export interface CallAudioInfo {
  format: "aac" | "flac" | "wav";
  mimeType: "audio/mp4" | "audio/flac" | "audio/wav";
  bytes: number;
  sampleRateHz: 16000;
  channels: 2;
  /** Stereo channels written by Simstim: left (0) is microphone/Me, right (1) is system/Them. */
  channelLayout: ["me", "them"];
  /** Ephemeral capability URL (`simstim-plugin://localhost/audio/<token>`) supporting fetch() and WebAudio. */
  url: string;
}

export interface LiveState {
  recording: boolean;
  path: string | null;
  startedAtMs: number | null;
  lines: string[];
  interimMe: string;
  interimThem: string;
  hearing: { meSilentMs: number; themSilentMs: number; mic: string } | null;
}

export type LiveEvent =
  | { type: "started"; path: string; startedAtMs: number }
  | { type: "stopped"; path: string }
  | { type: "line"; path: string; line: string }
  | { type: "interim"; me: string; them: string }
  | { type: "activity"; meSilentMs: number; themSilentMs: number; mic: string };

export interface WorkspaceFileEntry {
  relPath: string;
  bytes: number;
  modifiedMs: number;
}

export interface OpenLoopsState {
  exists: boolean;
  body: string;
  body_line: number;
  open_count: number;
  unread: number;
  updated: string | null;
  running: boolean;
}

export interface HttpFetchInit {
  method?: "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD";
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

export interface HttpFetchResponse {
  status: number;
  ok: boolean;
  headers: Record<string, string>;
  text: string;
}

export type LifecycleHookName =
  | "on_recording_started"
  | "on_recording_stopped"
  | "on_transcript_ready"
  | "on_summary_ready";

export interface SimstimSdk {
  ready(): Promise<SimstimContext>;
  readonly context: SimstimContext;
  onContextChange(cb: (ctx: SimstimContext) => void): () => void;

  settings: {
    getAll(): Promise<Record<string, unknown>>;
    onChange(cb: (settings: Record<string, unknown>) => void): () => void;
  };

  storage: {
    get<T = unknown>(key: string): Promise<T | null>;
    set(key: string, value: unknown): Promise<void>;
    delete(key: string): Promise<void>;
    listKeys(): Promise<string[]>;
  };

  secrets: {
    get(key: string): Promise<string | null>;
    set(key: string, value: string): Promise<void>;
    delete(key: string): Promise<void>;
  };

  calls: {
    list(): Promise<CallMeta[]>;
    search(query: string): Promise<CallSearchHit[]>;
    read(path: string): Promise<CallData>;
    getCurrent(): Promise<CallData | null>;
    create(input?: CallCreateInput): Promise<{ path: string }>;
    /** Resolves to the updated call, or `null` without the "calls:read" permission. */
    update(path: string, patch: CallPatch): Promise<CallData | null>;
    getAudio(path: string): Promise<CallAudioInfo | null>;
    onUpdated(
      cb: (ev: { path: string; fields: string[]; sourcePluginId: string | null }) => void,
    ): () => void;
  };

  live: {
    getState(): Promise<LiveState>;
    subscribe(
      options: { interim?: boolean; activity?: boolean },
      cb: (ev: LiveEvent) => void,
    ): () => void;
    subscribe(cb: (ev: LiveEvent) => void): () => void;
  };

  workspace: {
    listFiles(subdir?: string): Promise<WorkspaceFileEntry[]>;
    readFile(relPath: string): Promise<string>;
    writeFile(
      relPath: string,
      content: string,
      opts?: { expectedContent?: string },
    ): Promise<void>;
    /** Moves a file this plugin created to the Trash. */
    deleteFile(relPath: string): Promise<void>;
  };

  loops: {
    read(): Promise<OpenLoopsState>;
    save(body: string, expectedBody?: string | null): Promise<OpenLoopsState>;
  };

  http: {
    fetch(url: string, init?: HttpFetchInit): Promise<HttpFetchResponse>;
  };

  ai: {
    complete(
      request: string | { prompt: string; system?: string },
    ): Promise<{ text: string; modelLabel: string }>;
  };

  ui: {
    openCall(
      path: string,
      opts?: { timestamp?: string; tab?: "notes" | "summary" | "transcript" },
    ): Promise<void>;
    seekAudio(offsetSecs: number): Promise<void>;
    copyText(text: string): Promise<void>;
    notify(message: string, kind?: "info" | "error"): Promise<void>;
    setBadge(viewId: string, badge: string | number | null): Promise<void>;
    openExternal(url: string): Promise<void>;
  };

  hooks: {
    on(
      event: LifecycleHookName,
      handler: (payload: { path: string }) => Promise<void> | void,
    ): void;
  };

  actions: {
    on(
      actionId: string,
      handler: (payload: { path: string }) => Promise<void> | void,
    ): void;
  };
}

export declare const simstim: SimstimSdk;

declare global {
  interface Window {
    simstim: SimstimSdk;
  }
}
