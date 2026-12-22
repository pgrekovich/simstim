# Webhook Export

Posts a structured JSON payload (`title`, `date`, `durationSecs`, `people`,
`frontmatter`, `notes`, `summary`, `transcript`) to an HTTPS or `localhost`
webhook URL you configure.

- Configure the **Webhook URL** and optional **Bearer token** (saved in macOS
  Keychain) under **Settings > Plugins > Configure**.
- Trigger manually from any call's `...` menu (**Send call to webhook**) or
  automatically on `on_summary_ready`.
- Stamps `webhook_delivered_at` into the call's frontmatter after a `2xx`
  delivery.
