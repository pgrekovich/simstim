import { simstim } from "simstim-plugin://sdk/v1.js";

const API = "https://api.github.com/gists";
const NEW_TOKEN_URL =
  "https://github.com/settings/tokens/new?scopes=gist&description=Simstim";

const PARTS = {
  summary: { title: "Summary", field: "gist_summary", file: "summary.md" },
  transcript: { title: "Transcript", field: "gist_transcript", file: "transcript.md" },
};

function escapeMarkdown(text) {
  return text.replace(/[\\`*_~<>[\]#|]/g, "\\$&");
}

// Markdown joins neighboring lines, so each turn becomes its own paragraph.
function formatTranscript(transcript) {
  return transcript
    .split("\n")
    .filter((line) => line.trim())
    .map((line) => {
      const turn = line.match(/^\[(\d{2,}:\d{2}:\d{2})\] ([^:]+): (.*)$/);
      if (!turn) return escapeMarkdown(line);
      const [, time, speaker, text] = turn;
      return `\`${time}\` **${escapeMarkdown(speaker)}:** ${escapeMarkdown(text)}`;
    })
    .join("\n\n");
}

function buildGist(call, part) {
  const body = part === "transcript" ? formatTranscript(call.transcript) : call.summary.trim();
  const date = call.date.slice(0, 16).replace("T", " ");
  return {
    description: `${call.title} - ${PARTS[part].title.toLowerCase()}`,
    files: {
      [PARTS[part].file]: {
        content: `# ${escapeMarkdown(call.title)}\n\n${date}\n\n${body}\n`,
      },
    },
  };
}

function savedGist(call, part) {
  const url = call.frontmatter[PARTS[part].field] ?? "";
  const match = url.match(/^https:\/\/gist\.github\.com\/(?:[\w-]+\/)?([0-9a-f]+)$/i);
  return match ? { url, id: match[1] } : null;
}

async function github(method, url, body) {
  const token = await simstim.secrets.get("github_token");
  if (!token) {
    throw new Error("Add a GitHub token in Settings > Plugins > Share as Gist > Configure.");
  }
  const response = await simstim.http.fetch(url, {
    method,
    headers: {
      accept: "application/vnd.github+json",
      authorization: `Bearer ${token.trim()}`,
      "content-type": "application/json",
      // GitHub rejects requests without a user agent.
      "user-agent": "simstim-gist-share",
      "x-github-api-version": "2022-11-28",
    },
    body: body ? JSON.stringify(body) : undefined,
  });
  if (response.status === 401) {
    throw new Error("GitHub rejected the token. It may have expired or been revoked.");
  }
  return response;
}

function requireOk(response) {
  if (response.ok) return;
  if (response.status === 403 || response.status === 404) {
    throw new Error(
      `GitHub refused the request (HTTP ${response.status}). Check that the token can write gists.`,
    );
  }
  throw new Error(`GitHub returned HTTP ${response.status}.`);
}

// Changes an existing gist. Returns false when it no longer exists. GitHub also
// answers 404 when the token may not change a gist, and treating that as deleted
// would lose the link to a gist that is still online.
async function changeGist(method, id, body) {
  const response = await github(method, `${API}/${id}`, body);
  if (response.status !== 404) {
    requireOk(response);
    return true;
  }
  const check = await github("GET", `${API}/${id}`);
  if (check.status === 404) return false;
  requireOk(check);
  throw new Error("This token cannot change the gist. Use a token from the account that made it.");
}

async function shareCall(path, part) {
  const call = await simstim.calls.read(path);
  if (call.isRecording) throw new Error("Wait until the recording stops.");
  if (!call[part].trim()) throw new Error(`This call has no ${part} yet.`);

  const gist = buildGist(call, part);
  const saved = savedGist(call, part);
  if (saved && (await changeGist("PATCH", saved.id, gist))) return saved.url;

  const response = await github("POST", API, { ...gist, public: false });
  requireOk(response);
  const created = JSON.parse(response.text);
  try {
    await simstim.calls.update(path, {
      frontmatter: { [PARTS[part].field]: created.html_url },
    });
  } catch (err) {
    // Without the saved link the user could not find or delete this gist here.
    const removed = await changeGist("DELETE", created.id).then(
      () => true,
      () => false,
    );
    if (removed) throw err;
    throw new Error(`Could not save the link in the call. The gist is at ${created.html_url}`);
  }
  return created.html_url;
}

async function deleteGist(path, part) {
  const call = await simstim.calls.read(path);
  const saved = savedGist(call, part);
  if (!saved) return;
  await changeGist("DELETE", saved.id);
  await simstim.calls.update(path, { frontmatter: { [PARTS[part].field]: null } });
}

// macOS may refuse a copy that happens too long after the click.
function tryCopy(url) {
  return simstim.ui.copyText(url).then(
    () => true,
    () => false,
  );
}

for (const part of Object.keys(PARTS)) {
  simstim.actions.on(`share-${part}`, async ({ path }) => {
    const url = await shareCall(path, part);
    if (await tryCopy(url)) {
      await simstim.ui.notify("Gist link copied");
    } else {
      await simstim.ui.openExternal(url);
    }
  });
}

async function mountPanel() {
  const setup = document.getElementById("setup");
  const message = document.getElementById("message");
  const template = document.getElementById("part-template");
  const cards = {};
  let call = null;
  let hasToken = false;
  let busy = false;
  let refreshId = 0;

  function showMessage(text, isError = false) {
    message.textContent = text;
    message.className = isError ? "error" : "sp-muted";
    message.hidden = !text;
  }

  function render() {
    setup.hidden = hasToken;
    for (const [part, refs] of Object.entries(cards)) {
      const gist = call && savedGist(call, part);
      const hasText = Boolean(call?.[part].trim());
      const canSend = hasToken && hasText && !call.isRecording && !busy;

      refs.open.textContent = gist ? gist.url.replace("https://", "") : "";
      refs.open.title = gist ? `Open ${gist.url}` : "";
      refs.status.hidden = Boolean(gist);
      if (!call) refs.status.textContent = "Open a call to share it.";
      else if (call.isRecording) refs.status.textContent = "Available once recording stops.";
      else refs.status.textContent = hasText ? "Not shared" : `This call has no ${part} yet.`;

      refs.share.hidden = Boolean(gist);
      refs.share.disabled = !canSend;
      for (const name of ["copy", "open", "update", "remove"]) refs[name].hidden = !gist;
      refs.update.disabled = !canSend;
      refs.remove.disabled = !hasToken || busy;
    }
  }

  async function refresh() {
    const id = ++refreshId;
    try {
      const [nextCall, token] = await Promise.all([
        simstim.calls.getCurrent(),
        simstim.secrets.get("github_token"),
      ]);
      // A slower read of the previous call must not replace the open one.
      if (id !== refreshId) return;
      if (nextCall?.path !== call?.path) showMessage("");
      call = nextCall;
      hasToken = Boolean(token);
      render();
    } catch (err) {
      if (id === refreshId) showMessage(err.message, true);
    }
  }

  async function run(progress, task) {
    if (busy || !call) return;
    const { path } = call;
    busy = true;
    showMessage(progress);
    render();
    let result = "";
    let failed = false;
    try {
      result = await task(path);
    } catch (err) {
      result = err.message;
      failed = true;
    }
    busy = false;
    await refresh();
    // The user may have opened another call while GitHub was answering.
    if (call?.path === path) showMessage(result, failed);
    else if (failed) await simstim.ui.notify(`Share as Gist: ${result}`, "error");
  }

  for (const [part, { title }] of Object.entries(PARTS)) {
    const card = template.content.cloneNode(true);
    const refs = {};
    for (const el of card.querySelectorAll("[data-ref]")) refs[el.dataset.ref] = el;
    refs.title.textContent = title;
    cards[part] = refs;

    refs.share.addEventListener("click", () =>
      run("Creating gist...", async (path) => {
        const copied = await tryCopy(await shareCall(path, part));
        return copied ? "Gist created and link copied." : "Gist created.";
      }),
    );
    refs.update.addEventListener("click", () =>
      run("Updating gist...", async (path) => {
        await shareCall(path, part);
        return "Gist updated.";
      }),
    );
    refs.remove.addEventListener("click", () =>
      run("Deleting gist...", async (path) => {
        await deleteGist(path, part);
        return "Gist deleted.";
      }),
    );
    refs.copy.addEventListener("click", async () => {
      const copied = await tryCopy(savedGist(call, part).url);
      showMessage(copied ? "Link copied." : "Could not copy. Click the link to open it.", !copied);
    });
    refs.open.addEventListener("click", () => {
      simstim.ui
        .openExternal(savedGist(call, part).url)
        .catch((err) => showMessage(err.message, true));
    });
    document.getElementById("parts").append(card);
  }

  document.getElementById("create-token").addEventListener("click", () => {
    simstim.ui.openExternal(NEW_TOKEN_URL).catch((err) => showMessage(err.message, true));
  });

  simstim.onContextChange(() => void refresh());
  simstim.calls.onUpdated(() => void refresh());
  simstim.settings.onChange(() => void refresh());

  await refresh();
  document.getElementById("app").hidden = false;
}

await simstim.ready();
if (simstim.context.slot === "session.drawer") {
  await mountPanel();
}
