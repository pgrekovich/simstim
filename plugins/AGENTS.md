# Building a Simstim plugin

Instructions for coding agents. `CLAUDE.md` is a symlink to this file.

Read [docs/plugins.md](../docs/plugins.md) for the manifest, permissions and
hooks, and [simstim-plugin.d.ts](simstim-plugin.d.ts) for the exact SDK. Use
only what those files list; do not guess methods. Then copy the closest example:

- [transcript-glossary](transcript-glossary/): call tab, settings, transcript
  edits in a hook.
- [webhook-export](webhook-export/): menu action, HTTP request, Keychain secret.

## Where to work

- Private plugin: any folder outside this repository. The user connects it
  with **Settings > Plugins > Link dev**, enables it, and clicks **Reload**
  after changes.
- Community plugin: `plugins/<id>/` in this repository, sent as a pull request.

A plugin is `plugin.toml`, `README.md`, `index.html` and `main.js`. There is no
build step: write plain HTML, CSS and ES modules, with no npm packages, bundles
or remote scripts. Do not change Simstim itself to make a plugin work.

## Rules

- Register every `hooks.on` and `actions.on` handler at the top level of
  `main.js`, before the first `await`. Simstim may call them right after load.
- The same `index.html` also loads in a hidden frame for hooks and actions.
  Draw the interface only when `simstim.context.slot` matches the view, and
  keep state in `simstim.storage`: hidden frames are unloaded when idle.
- Declare only the permissions the code uses. Prefer `network:<host>` to
  `network`, and keep tokens in a `secret` setting.
- When editing `notes`, `summary` or `transcript`, pass the matching
  `expected...` value from the last read. On `ERR_CONFLICT`, read again.
- Transcript lines must stay `[hh:mm:ss] Speaker: text`. Transcript and summary
  are locked while the call is recording.
- `on_transcript_ready` delays the automatic summary, so keep it short. Make
  automatic behavior an opt-in setting.
- Use the classes and color variables of `simstim-plugin://sdk/theme.css`.
  Check light and dark themes, and a side panel about 300 px wide.
- Insert call text with `textContent`, never `innerHTML`.

## What the sandbox blocks

| Does not work | Use instead |
| --- | --- |
| `fetch()` to other hosts, `XMLHttpRequest`, WebSocket | `simstim.http.fetch` |
| `localStorage`, `indexedDB`, cookies | `simstim.storage` |
| `alert()`, `confirm()`, `prompt()` | Inline UI or `simstim.ui.notify` |
| `window.open()`, external links | `simstim.ui.openExternal` |
| Starting or stopping a recording | Not available to plugins |

## Before you finish

1. For a community plugin, run from the repository root:

   ```sh
   python3 scripts/checks/validate-plugins.py --write
   python3 scripts/checks/validate-plugins.py
   ```

   Never edit `plugins/index.json` by hand. Raise `version` in `plugin.toml`
   when changing a published plugin, or users will not be offered the update.
2. You cannot click through the app yourself, so tell the user what to try:
   which tab, menu item or hook, and the expected result. Say what you did not
   test.
