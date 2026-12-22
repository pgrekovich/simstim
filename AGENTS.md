# Working on simstim

simstim records calls on Apple Silicon Macs running macOS 14.2+ and
transcribes them locally into Markdown files. Read
[the architecture](docs/architecture.md) and
[development instructions](docs/development.md) before changing the pipeline.
`CLAUDE.md` is a symlink to this file; edit `AGENTS.md`.

To build a plugin rather than change Simstim, follow
[plugins/AGENTS.md](plugins/AGENTS.md) instead.

## Product constraints

- Files are the database. One call is one Markdown file and optional audio
  beside it. Files must remain usable by other tools without an export step.
  Do not make a database, index or cache the source of truth.
- Audio stays local unless the user explicitly grants a plugin `"audio:read"`
  access. Optional built-in cloud AI is text-only through the user's Claude Code
  or Codex setup, or optional direct API keys. Automatic summaries are an
  explicit, reversible choice in onboarding.
- No Simstim accounts, telemetry, upsell or AI credits. Official helpers
  own subscription login and credentials; do not add an OAuth client.
  User-supplied OpenAI, Anthropic and OpenRouter API keys and plugin secrets are
  optional and stored only in macOS Keychain, never in settings or call files.
  Network activity is model downloads, Simstim and official AI helper version
  checks against their GitHub releases, explicit Simstim updates and official AI
  helper setup/authentication, optional AI or connector calls, explicit Browse
  fetches of the GitHub plugin catalog, and requests made by user-enabled
  plugins with declared network permissions.
- Recording starts only on an explicit user action.
- Keep user notes separate from generated text. Re-transcription replaces
  the transcript section; it must preserve notes and metadata, including unknown
  `extra_frontmatter` keys. Custom speaker labels in `[hh:mm:ss] Speaker: text`
  lines must remain grouped and seekable.
- `Open loops.md` is shared with the user and other editors. AI output is
  a delta applied to lines that have not changed; Simstim never rewrites or
  deletes the user's lines there, except moving checked items to Done and
  pruning Done after four weeks.
- One writer per session file. Live edits go through the recording worker;
  updates to finished files use atomic replacement and shared file guards.
  Keep finalized transcript segments on disk and flush audio periodically.
  Continuation must preserve existing audio and timestamps; partial audio
  must never cause earlier transcript text to be lost.
- No feature bloat. Add features that improve recording, transcription and
  working with call files. AI being able to implement a feature is not a
  reason to add it. PDFs, sharing and general automation belong in the
  user's assistant. Recording, transcription and files must remain useful
  with built-in AI disabled. In-app connectors allow restricted reads only.

## Changes and validation

Reply in the language the contributor uses. Keep code, comments,
documentation and UI copy in English. Use conventional commits, no AI
co-author trailers and no em dash characters. Keep platform-specific code
behind the existing interfaces.

Run all four checks from the repository root:

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
(cd apps/desktop && pnpm test)
(cd apps/desktop && pnpm build)
```

Test observable behavior: audio samples, file contents, IPC and error paths.
Fix flaky tests rather than retrying them. Never download models in tests.
Capture and interface changes also need maintainer testing on a real Mac
before merging. See [release checks](docs/releases.md) for distribution.

Preserve comments that explain data-loss risks, timing, permissions and
external API constraints. Describe current behavior; keep personal feedback,
implementation diaries and completed task plans out of the repository.
