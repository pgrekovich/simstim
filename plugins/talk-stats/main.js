import { simstim } from "simstim-plugin://sdk/v1.js";
import { computeStats, formatClock, formatDuration } from "./stats.js";

const root = document.getElementById("app");
const OTHER_COLORS = 5;

function el(tag, className, ...children) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  node.append(...children);
  return node;
}

function plural(count, word) {
  return `${count.toLocaleString()} ${word}${count === 1 ? "" : "s"}`;
}

/** "Me" keeps the neutral color it has in the transcript; others get their own. */
function speakerColors(speakers) {
  const colors = new Map();
  let next = 0;
  for (const { name } of speakers) {
    colors.set(name, name === "Me" ? "var(--speaker-me)" : `var(--speaker-${(next++ % OTHER_COLORS) + 1})`);
  }
  return colors;
}

function swatch(tag, color, className) {
  const node = el(tag, className);
  node.style.background = color;
  return node;
}

function renderSpeakers(stats, colors, jump) {
  const bar = el("div", "share");
  bar.setAttribute("aria-hidden", "true");
  const list = el("ul", "speakers");
  for (const speaker of stats.speakers) {
    const part = swatch("span", colors.get(speaker.name));
    part.style.flex = `${speaker.seconds} 1 0`;
    bar.append(part);

    const detail = el(
      "div",
      "detail",
      `about ${formatDuration(speaker.seconds)} · ${plural(speaker.words, "word")} · ${plural(speaker.questions, "question")}`,
    );
    const item = el(
      "li",
      "",
      el("div", "name", swatch("span", colors.get(speaker.name), "dot"), el("span", "", speaker.name)),
      el("div", "percent", `${speaker.percent}%`),
      detail,
    );
    if (speaker.monologue) {
      const link = el("button", "link", formatClock(speaker.monologue.timestamp));
      link.type = "button";
      link.title = "Show in transcript";
      link.addEventListener("click", () => jump(speaker.monologue.timestamp));
      item.append(
        el("div", "detail", `Longest monologue: about ${formatDuration(speaker.monologue.seconds)}, from `, link),
      );
    }
    list.append(item);
  }
  return el(
    "section",
    "",
    el("div", "heading", el("h2", "", "Talk time"), el("span", "", `about ${formatDuration(stats.talkSeconds)} of speech`)),
    bar,
    list,
  );
}

function renderTimeline(stats, colors, total, jump) {
  const timeline = el("div", "timeline");
  timeline.title = "Click to show this moment in the transcript";
  for (const { name } of stats.speakers) {
    const lane = el("div", "lane");
    lane.title = name;
    for (const line of stats.lines) {
      if (line.speaker !== name) continue;
      const mark = swatch("span", colors.get(name));
      mark.style.left = `${(line.start / total) * 100}%`;
      mark.style.width = `${(line.seconds / total) * 100}%`;
      lane.append(mark);
    }
    timeline.append(lane);
  }
  timeline.addEventListener("click", (event) => {
    const box = timeline.getBoundingClientRect();
    const seconds = ((event.clientX - box.left) / box.width) * total;
    const line = stats.lines.findLast((candidate) => candidate.start <= seconds) ?? stats.lines[0];
    jump(line.timestamp);
  });
  return el(
    "section",
    "",
    el("h2", "", "Timeline"),
    timeline,
    el("div", "scale", el("span", "", "0:00"), el("span", "", formatDuration(total))),
  );
}

function renderQuestions(stats, jump) {
  const list = el("ul", "questions");
  for (const question of stats.questions) {
    const row = el(
      "button",
      "question",
      el("time", "", formatClock(question.timestamp)),
      el("span", "", el("span", "who", `${question.speaker}: `), question.text),
    );
    row.type = "button";
    row.title = "Show in transcript";
    row.addEventListener("click", () => jump(question.timestamp));
    list.append(el("li", "", row));
  }
  return el(
    "section",
    "",
    el("div", "heading", el("h2", "", "Questions"), el("span", "", String(stats.questions.length))),
    list,
  );
}

function render(call) {
  root.replaceChildren();
  if (!call) return root.append(el("p", "empty", "Open a call to see its stats."));
  if (call.isRecording) return root.append(el("p", "empty", "Stats appear when the recording stops."));
  const stats = computeStats(call.transcript);
  if (stats.speakers.length === 0) {
    return root.append(el("p", "empty", "This call has no transcript to count."));
  }

  const jump = (timestamp) => {
    simstim.ui
      .openCall(call.path, { timestamp, tab: "transcript" })
      .catch((err) => simstim.ui.notify(String(err?.message ?? err), "error"));
  };
  const colors = speakerColors(stats.speakers);
  const total = Math.max(call.durationSecs ?? 0, stats.endSeconds);
  root.append(renderSpeakers(stats, colors, jump), renderTimeline(stats, colors, total, jump));
  if (stats.questions.length > 0) root.append(renderQuestions(stats, jump));
}

let latest = 0;
async function refresh() {
  // Switching calls quickly must not let a slower, older read win.
  const request = ++latest;
  try {
    const call = await simstim.calls.getCurrent();
    if (request === latest) render(call);
  } catch (err) {
    if (request === latest) {
      root.replaceChildren(el("p", "empty", `Could not read this call: ${err?.message ?? err}`));
    }
  }
}

await simstim.ready();
if (simstim.context.slot === "session.tab") {
  root.hidden = false;
  // A theme change also lands here; only another call or recording state matters.
  let shown = `${simstim.context.activeCallPath}|${simstim.context.isRecording}`;
  simstim.onContextChange((context) => {
    const key = `${context.activeCallPath}|${context.isRecording}`;
    if (key === shown) return;
    shown = key;
    void refresh();
  });
  simstim.calls.onUpdated(({ path }) => {
    if (path === simstim.context.activeCallPath) void refresh();
  });
  await refresh();
}
