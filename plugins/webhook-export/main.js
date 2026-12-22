import { simstim } from "simstim-plugin://sdk/v1.js";

async function deliverCall(path) {
  const settings = await simstim.settings.getAll();
  const url = String(settings.webhook_url ?? "").trim();
  if (!url) {
    throw new Error("Set a Webhook URL in Settings > Plugins > Webhook Export > Configure.");
  }

  const call = await simstim.calls.read(path);
  const token = await simstim.secrets.get("bearer_token");
  const headers = {
    "content-type": "application/json",
  };
  if (token) {
    headers.authorization = `Bearer ${token}`;
  }

  const payload = {
    event: "simstim.call",
    sentAt: new Date().toISOString(),
    call: {
      title: call.title,
      date: call.date,
      durationSecs: call.durationSecs,
      people: call.people,
      frontmatter: call.frontmatter,
      notes: call.notes,
      summary: call.summary,
      summaryModel: call.summaryModel,
      transcript: call.transcript,
    },
  };

  const response = await simstim.http.fetch(url, {
    method: "POST",
    headers,
    body: JSON.stringify(payload),
    timeoutMs: 30000,
  });

  if (!response.ok) {
    throw new Error(`Webhook returned HTTP ${response.status}`);
  }

  await simstim.calls.update(path, {
    frontmatter: {
      webhook_delivered_at: new Date().toISOString(),
    },
  });
}

simstim.hooks.on("on_summary_ready", async ({ path }) => {
  const settings = await simstim.settings.getAll();
  if (!settings.auto_send_after_summary) return;
  const url = String(settings.webhook_url ?? "").trim();
  if (!url) return;
  await deliverCall(path);
});

simstim.actions.on("send-webhook", async ({ path }) => {
  await deliverCall(path);
  await simstim.ui.notify("Call sent to webhook");
});

await simstim.ready();
