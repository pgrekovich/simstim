# Simstim Plugins

Each subfolder in `plugins/` is an optional, sandboxed extension that users can
install in one click from **Settings > Plugins > Browse**.

You can also keep private plugins locally in `~/.config/simstim/plugins/<your-id>/`
(or link a working folder via **Settings > Plugins > Link dev**) without opening
a pull request.

## Build a plugin (with or without an AI assistant)

Point Claude Code, Codex or your editor at:

- [plugins/AGENTS.md](AGENTS.md) - short build instructions and sandbox limits for coding agents
- [docs/plugins.md](../docs/plugins.md) - full manifest, UI slot, permission and hook specification
- [plugins/simstim-plugin.d.ts](simstim-plugin.d.ts) - TypeScript definitions for `simstim-plugin://sdk/v1.js`
- [plugins/transcript-glossary/](transcript-glossary/) - reference call-tab and transcript post-processing plugin
- [plugins/talk-stats/](talk-stats/) - reference read-only call tab with transcript links and local call audio analysis
- [plugins/webhook-export/](webhook-export/) - reference menu-action, Keychain secret and HTTP webhook plugin

Minimal layout:

```text
my-plugin/
├── plugin.toml
├── README.md
├── index.html
└── main.js
```

Click **Reload** on your plugin card in **Settings > Plugins** to test changes
immediately without restarting Simstim.

## Submitting a community plugin

1. Create `plugins/<your-plugin-id>/` with readable HTML, CSS and ES modules.
   Do not commit minified bundler output or remote `<script src="https://...">`
   tags: reviewers and users must be able to read what runs on their notes.
2. Declare only the `permissions` your plugin actually uses.
3. Update `plugins/index.json` and run the validator from the repository root:

```sh
python3 scripts/checks/validate-plugins.py --write
python3 scripts/checks/validate-plugins.py
```

4. Open a pull request describing what the plugin does and how you tested it.
