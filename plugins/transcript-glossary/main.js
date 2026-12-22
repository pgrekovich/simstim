import { simstim } from "simstim-plugin://sdk/v1.js";

const STORAGE_KEY = "rules_v1";

function escapeRegExp(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function evaluateRules(transcript, rules) {
  let output = transcript;
  let totalMatches = 0;
  for (const rule of rules) {
    if (!rule || typeof rule.from !== "string" || !rule.from) continue;
    const flags = rule.matchCase ? "gu" : "giu";
    const regex = new RegExp(escapeRegExp(rule.from), flags);
    const hits = output.match(regex);
    if (hits && hits.length > 0) {
      totalMatches += hits.length;
      output = output.replace(regex, () => String(rule.to ?? ""));
    }
  }
  return { output, totalMatches };
}

async function loadRules() {
  const saved = await simstim.storage.get(STORAGE_KEY);
  return Array.isArray(saved) ? saved : [];
}

async function applyGlossaryToCall(path) {
  const rules = await loadRules();
  if (rules.length === 0) return 0;
  const call = await simstim.calls.read(path);
  if (call.isRecording || !call.transcript.trim()) return 0;

  const { output, totalMatches } = evaluateRules(call.transcript, rules);
  if (totalMatches === 0 || output === call.transcript) return 0;

  await simstim.calls.update(path, {
    transcript: output,
    expectedTranscript: call.transcript,
  });
  return totalMatches;
}

simstim.hooks.on("on_transcript_ready", async ({ path }) => {
  const settings = await simstim.settings.getAll();
  if (!settings.auto_apply) return;
  await applyGlossaryToCall(path);
});

simstim.actions.on("apply-glossary", async ({ path }) => {
  const count = await applyGlossaryToCall(path);
  if (count === 0) {
    await simstim.ui.notify("No glossary rules matched this transcript.");
  }
});

async function mountTabUi() {
  const root = document.getElementById("app");
  const matchSummary = document.getElementById("match-summary");
  const statusLine = document.getElementById("status-line");
  const applyBtn = document.getElementById("apply-btn");
  const addForm = document.getElementById("add-form");
  const fromInput = document.getElementById("from-input");
  const toInput = document.getElementById("to-input");
  const caseInput = document.getElementById("case-input");
  const rulesContainer = document.getElementById("rules-container");

  root.hidden = false;
  let rules = await loadRules();
  let currentCall = null;

  async function refreshPreview() {
    currentCall = await simstim.calls.getCurrent();
    const transcript = currentCall?.transcript ?? "";
    const { totalMatches } = evaluateRules(transcript, rules);
    matchSummary.textContent =
      totalMatches === 1 ? "1 match in this call" : `${totalMatches} matches in this call`;
    await simstim.ui.setBadge("glossary-tab", totalMatches > 0 ? totalMatches : null);

    if (!currentCall) {
      statusLine.textContent = "Open a call to preview replacements.";
      applyBtn.disabled = true;
    } else if (currentCall.isRecording) {
      statusLine.textContent = "Replacements can be applied once recording stops.";
      applyBtn.disabled = true;
    } else {
      statusLine.textContent =
        rules.length === 0
          ? "Add a rule below to replace terms or speaker names."
          : `${rules.length} active ${rules.length === 1 ? "rule" : "rules"}`;
      applyBtn.disabled = totalMatches === 0;
    }
  }

  function renderRules() {
    rulesContainer.textContent = "";
    for (let i = 0; i < rules.length; i += 1) {
      const rule = rules[i];
      const row = document.createElement("div");
      row.className = "rule-row";

      const left = document.createElement("div");
      const fromSpan = document.createElement("span");
      fromSpan.className = "sp-mono";
      fromSpan.textContent = rule.from;

      const arrow = document.createElement("span");
      arrow.className = "arrow";
      arrow.textContent = "->";

      const toSpan = document.createElement("span");
      toSpan.className = "sp-mono";
      toSpan.textContent = rule.to;

      left.append(fromSpan, arrow, toSpan);
      if (rule.matchCase) {
        const badge = document.createElement("span");
        badge.className = "sp-badge";
        badge.style.marginLeft = "8px";
        badge.textContent = "case";
        left.append(badge);
      }

      const removeBtn = document.createElement("button");
      removeBtn.type = "button";
      removeBtn.className = "remove-btn";
      removeBtn.textContent = "Remove";
      removeBtn.addEventListener("click", async () => {
        rules = rules.filter((_, idx) => idx !== i);
        await simstim.storage.set(STORAGE_KEY, rules);
        renderRules();
        await refreshPreview();
      });

      row.append(left, removeBtn);
      rulesContainer.append(row);
    }
  }

  addForm.addEventListener("submit", async (event) => {
    event.preventDefault();
    const from = fromInput.value;
    const to = toInput.value;
    if (!from.trim()) return;
    rules = [...rules, { from, to, matchCase: caseInput.checked }];
    await simstim.storage.set(STORAGE_KEY, rules);
    fromInput.value = "";
    toInput.value = "";
    caseInput.checked = false;
    renderRules();
    await refreshPreview();
  });

  applyBtn.addEventListener("click", async () => {
    if (!currentCall || currentCall.isRecording) return;
    applyBtn.disabled = true;
    try {
      const count = await applyGlossaryToCall(currentCall.path);
      statusLine.textContent = `Updated ${count} ${count === 1 ? "occurrence" : "occurrences"}.`;
      await refreshPreview();
    } catch (err) {
      await simstim.ui.notify(err instanceof Error ? err.message : String(err), "error");
    }
  });

  simstim.onContextChange(() => void refreshPreview());
  simstim.calls.onUpdated(() => void refreshPreview());

  renderRules();
  await refreshPreview();
}

await simstim.ready();
if (simstim.context.slot === "session.tab") {
  await mountTabUi();
}
