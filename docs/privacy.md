# Privacy and your files

simstim has no account system, hosted notes database, analytics or telemetry.
This document describes simstim itself and its optional AI subprocesses.

## Audio

Capture starts only after you choose Record or accept a call-detection
banner. Detecting microphone activity does not authorize recording.
Microphone and system audio are processed locally. simstim itself never uploads
audio to a transcription service. An optional plugin can read saved call audio
files only if it declares `"audio:read"` and you explicitly grant it audio
access in Settings > Plugins.

By default, audio is retained beside the Markdown note. During capture it is
written incrementally as WAV, then encoded to AAC after Stop. FLAC is an
advanced configuration option. If encoding fails, the WAV is retained.

## Text and AI

Local transcription, ordinary search and editing notes do not use an AI
cloud service. Automatic summaries are optional and visible in onboarding.
If enabled, the note's text and transcript are passed to your configured
Claude Code or Codex CLI, or directly to OpenAI, Anthropic or OpenRouter
when you select an API provider. That provider's terms apply. OpenRouter
routes text to the selected model's upstream provider.

Ask this call and Ask your notes send your question, bounded conversation
history and the note text read through the helper or restricted API tools to
the selected provider. Ask this call can
read other notes for context too. In-app chat is held in memory and does not
become part of your Markdown unless you copy it yourself. The external CLI
may retain its own session logs under its own settings and policies.

Keep open loops, if enabled, adds the open items of `Open loops.md` to each
automatic summary request, so the summary can report which of them the call
finished. Update now sends nothing for calls whose summary already has an
Open loops section. For older calls it sends each call's notes, summary and
transcript text with the file's open and recently finished items, one
request per call.

Calendar context, if enabled, queries your supported Claude Code calendar
connector for the call's time window. The matched event name and attendees
can be included in the note and summary prompt. A connector-enabled quick
question can read supported external records. These calls use the services
you configured, not simstim servers. See [AI setup](your-ai.md#connectors-inside-simstim).

Direct API keys are optional and stored only in macOS Keychain, never in
settings, call files or browser storage. Saved keys are not returned to the
interface. Model discovery uses your entered or saved key to read provider metadata
without sending notes or making an inference request. Saved-key catalogs
load only when you open the API section; Refresh models reloads the list. API usage is billed separately
by the provider. You can replace or remove keys in Settings. API requests have
no automatic retries; removing a key does not stop a request already sent.

To keep text local, turn off automatic summaries and do not use the in-app
AI questions or manual Summarize action. Use your own local tools on the
finished files if desired.

## Storage, editing and deletion

Notes default to `~/Documents/simstim`; choose any folder in Settings.
Models live in `~/Library/Application Support/simstim/models/`. Settings and
prompts are in `~/.config/simstim/`, or `$XDG_CONFIG_HOME/simstim/` when set.

Markdown and audio are ordinary, unencrypted files. Your Mac's access
controls, disk encryption, backups and folder-sync settings apply. Choosing
a cloud-synced folder can sync those files through that service.

simstim serializes its own updates and reserves a live file until its worker
has finished saving. Other editors and sync tools do not share that lock.
Edit files externally when simstim is not recording or processing them.
Improving a transcript replaces its transcript section. Keep a copy if you
want to preserve manual changes to that section.

Deleting a note in simstim moves it and its audio to the macOS Trash.
An advanced `delete_audio_after_retranscribe` option is off by default;
enabling it permanently deletes audio after a successful accurate pass.
Removing the application does not delete your notes, models or AI helpers.
Helpers live in `~/Library/Application Support/simstim/helpers/`; provider
subscription credentials are stored separately by the provider's own tool.
User-supplied API keys remain in macOS Keychain until removed in Settings.

## Diagnostics

Simstim writes what it reports while running (device names, call app
bundle identifiers, file paths, error messages) to a daily log under
`~/Library/Logs/Simstim`, keeping seven days. The log never contains note
text, transcript lines or audio, and nothing reads or sends it; **Reveal in
Finder** in Settings shows it for a bug report you choose to file.

## Network activity

- Initial and explicitly requested speech-model downloads use the upstream
  Hugging Face/GitHub URLs in the model registry.
- Simstim's own update check reads `latest.json` from the project's GitHub
  releases on launch and focus, at most once per day during an app run,
  sending nothing but the request. **Check for new version** in Settings
  requests it explicitly. Installing an update is always a click; the
  signed archive is verified before it replaces the app.
- Provider update checks read public release metadata from Anthropic and
  OpenAI GitHub releases for installed helpers. Checks run on launch and
  focus, at most once per day during an app run, without sending notes or
  account credentials. **Check for updates** in Settings explicitly requests
  fresh metadata regardless of the automatic daily interval. Offline
  automatic checks are silent.
- Explicit AI setup and helper updates download official helpers from Anthropic or OpenAI
  GitHub releases. The helper opens provider-owned browser authentication.
  simstim does not read helper passwords or authentication tokens.
- Assistant discovery runs the helper's version and authentication-status
  commands. Model discovery reads the official helpers' model catalogs
  without starting an AI turn or sending notes. The provider controls any
  network activity of these commands.
- Optional AI and connector calls use the CLI's configured providers, or
  direct text requests to api.openai.com, api.anthropic.com or openrouter.ai
  for the selected API provider. API keys are sent only to that service in
  authentication headers. API model discovery reads authenticated model
  catalogs from those same services when opening the API settings with a
  saved key, or explicitly choosing Load models or Refresh models. It sends
  no note text and stores no catalog on disk.
- Opening external links uses your normal browser.
- Helper binaries download only after an explicit Update providers or
  Settings action.
- Opening **Settings > Plugins > Browse** reads `plugins/index.json` from
  GitHub; installing a community plugin downloads its files from GitHub and
  verifies their SHA-256 hashes. No plugin catalog requests run on launch.
- User-enabled plugins that declare `"network"` or `"network:<host>"` can make
  requests to those destinations through Simstim's HTTP bridge.

## Plugins

No plugins are installed or enabled by default. Installed plugins run inside
sandboxed iframes without access to live microphone or system-audio capture and
cannot start or stop recording. Each plugin's capabilities are listed in
**Settings > Plugins**. Secret plugin settings live in macOS Keychain under
`simstim.plugin.<id>`. Saved call audio is hidden from plugins unless a plugin
declares `"audio:read"` and you explicitly confirm audio access (revocable at
any time in Settings). Without a `"network"` permission, a plugin's requests,
remote images and page navigation are blocked. WebKit offers no switch for
WebRTC inside the sandbox, so a deliberately malicious plugin could still open
such a connection: install only plugins whose source you trust. See [plugins](plugins.md).

Your assistant, connectors, sync provider and operating system have their
own data policies. simstim does not access helper or connector credentials
directly; it reads only its own user-supplied API keys from Keychain.
For a security concern, see [SECURITY.md](../SECURITY.md).
