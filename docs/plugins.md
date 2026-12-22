# Plugins

Simstim plugins extend the interface and post-call workflows without changing
Simstim's recording or local-transcription core.

A plugin is a plain directory containing `plugin.toml`, `README.md` and local
HTML/CSS/ES module files. It runs inside a sandboxed `<iframe sandbox="allow-scripts">`
and talks to Simstim over a permission-checked SDK (`simstim-plugin://sdk/v1.js`).

## Installing and managing plugins

Open **Settings > Plugins**:

- **Browse**: fetches the community catalog from `pgrekovich/simstim/tree/main/plugins`
  when you open the tab, shows each plugin's declared permissions, verifies every
  file's SHA-256 hash, and installs into `~/.config/simstim/plugins/<id>/`.
- **Install from folder...**: copies a local plugin folder into
  `~/.config/simstim/plugins/<id>/`.
- **Link dev**: symlinks a local working directory into `~/.config/simstim/plugins/<id>/`
  so you can edit files in place and click **Reload** without restarting Simstim.

No plugins run by default. Local folders placed into `~/.config/simstim/plugins/`
start disabled until you enable them in Settings.

## Audio and recording boundaries

- Plugins cannot start or stop recording, dismiss the call banner or tap live raw
  microphone/system-audio capture streams.
- Ordinary call permissions (`calls:read`, `calls:write`, `workspace:read`) expose
  text only.
- Reading saved call audio files (`.m4a`, `.flac`, `.wav`) requires **both**
  `"audio:read"` in `plugin.toml` and an explicit user confirmation stored in
  `config.toml` under `plugin_audio_grants`. You can revoke audio access for any
  plugin at any time in **Settings > Plugins**.

## Building a plugin

Point your editor, Claude Code or Codex at
[`plugins/AGENTS.md`](../plugins/AGENTS.md), this document and
[`plugins/simstim-plugin.d.ts`](../plugins/simstim-plugin.d.ts). No build tool, bundler or Rust toolchain is needed.

### 1. Create `plugin.toml`

```toml
schema_version = 1
id = "my-helper"
name = "My Helper"
version = "0.1.0"
description = "Short summary shown in Settings > Plugins."
author = "Your Name"
entry = "index.html"

permissions = [
  "calls:read",
  "calls:write",
]

hooks = ["on_transcript_ready"]

[[views]]
id = "helper-tab"
slot = "session.tab" # "session.tab" | "session.drawer" | "sidebar.view"
title = "Helper"
icon = "sparkles"

[[actions]]
id = "run-helper"
slot = "session.action"
title = "Run My Helper"
allow_while_recording = false

[[settings]]
key = "api_token"
type = "secret" # "string" | "number" | "boolean" | "select" | "secret"
label = "API token"
description = "Saved in macOS Keychain under simstim.plugin.my-helper."
```

Note: using `type = "secret"` requires `"secrets"` in `permissions`.

### 2. Write `index.html` and `main.js`

Import Simstim's theme tokens and ES module SDK:

```html
<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <link rel="stylesheet" href="simstim-plugin://sdk/theme.css" />
  </head>
  <body class="sp-surface">
    <div id="out"></div>
    <script type="module" src="./main.js"></script>
  </body>
</html>
```

```js
import { simstim } from "simstim-plugin://sdk/v1.js";

simstim.hooks.on("on_transcript_ready", async ({ path }) => {
  const call = await simstim.calls.read(path);
  // Post-process call.transcript, call.notes or call.frontmatter:
  await simstim.calls.update(path, {
    frontmatter: { processed_by_helper: "true" },
  });
});

await simstim.ready();
if (simstim.context.slot === "session.tab") {
  const call = await simstim.calls.getCurrent();
  document.getElementById("out").textContent = call
    ? `Loaded: ${call.title}`
    : "Open a call";
}
```

## UI slots and lifecycle hooks

| Extension point | Where it appears |
| --- | --- |
| `session.tab` | Pill tab next to `Notes`, `Summary` and `Transcript` on the open call |
| `session.drawer` | Right-hand resizable side panel beside the open call (works live during calls too) |
| `sidebar.view` | Pinned row in the left sidebar under `Open loops`, opening a full-pane workspace view |
| `session.action` | Item in a call's `...` menu and sidebar right-click context menu |
| `on_recording_started` | Fires right after recording begins |
| `on_recording_stopped` | Fires after capture stops and audio encoding finishes |
| `on_transcript_ready` | Fires after the final transcript is ready (after Whisper's accurate pass when enabled) and before automatic summarization |
| `on_summary_ready` | Fires after summary generation completes |

## Permissions reference

| Permission | Grants |
| --- | --- |
| `calls:read` | List, search and read calls (`title`, `date`, `people`, `frontmatter`, `notes`, `summary`, `transcript`) |
| `calls:write` | Create calls or update `title`, `people`, custom `frontmatter`, `notes`, `summary` and `transcript` |
| `audio:read` | Read saved stereo call audio (`left = Me`, `right = Them`, 16 kHz) via `calls.getAudio` or stream it via `http.fetch` (`bodyFromCallAudio` / `multipartCallAudio`), subject to explicit user approval |
| `live:read` | Read and subscribe to live recording lines, interim speech drafts and voice activity |
| `workspace:read` | List and read non-audio text/Markdown/JSON files in the notes folder |
| `workspace:write` | Atomically write files in the notes folder and move files the plugin created to the Trash (call `.md` files and `Open loops.md` remain protected) |
| `loops:read` / `loops:write` | Read or update `Open loops.md` with conflict detection |
| `ai:complete` | Run text-only prompts through the user's configured Simstim AI provider |
| `secrets` | Read/write this plugin's own secrets in macOS Keychain (`simstim.plugin.<id>`) |
| `network` | Make CORS-free HTTP/HTTPS requests to any host via `simstim.http.fetch`, and load remote images |
| `network:<host>` | Make HTTP/HTTPS requests restricted to `<host>`, `<host>:<port>` or `*.<domain>` |

## Transcript and frontmatter conventions

- Transcript lines follow `[hh:mm:ss] Speaker: text`. Plugins may rename `Them`
  (or individual lines) to participant names such as `[00:01:12] Alex: ...`;
  Simstim groups consecutive turns by speaker name and preserves click-to-seek
  timestamps.
- While a call is actively recording, `calls.update` accepts `title`, `notes`
  and custom `frontmatter` updates (routed through the recording worker), and
  refuses `transcript` / `summary` edits until recording stops.
- A nested frontmatter value, such as an Obsidian `tags:` list, reads as text
  that starts with a newline. Leave such keys out of a patch to keep them as is.
- Custom frontmatter keys saved via `frontmatter: { my_key: "value" }` survive
  all Simstim title edits, summaries, continuations and re-transcriptions.

## Publishing to `plugins/`

To share a plugin with other Simstim users:

1. Place your readable HTML/CSS/ES module files in `plugins/<your-id>/` (no
   minified bundles or remote script URLs).
2. Run `python3 scripts/checks/validate-plugins.py --write` to update
   `plugins/index.json` with SHA-256 checksums.
3. Open a pull request to `pgrekovich/simstim`.
