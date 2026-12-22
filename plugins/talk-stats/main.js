import { simstim } from "simstim-plugin://sdk/v1.js";
import { computeStats, formatClock, formatDuration } from "./stats.js";
import { analyzeVoice, describeIntonation, SAMPLE_RATE } from "./voice.js";

const root = document.getElementById("app");
const OTHER_COLORS = 5;

/** Finished analyses, newest last, so reopening a call is instant. */
const CACHE_KEY = "voice_v1";
const CACHE_LIMIT = 50;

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

function linkTo(timestamp, jump) {
  const link = el("button", "link", formatClock(timestamp));
  link.type = "button";
  link.title = "Show in transcript";
  link.addEventListener("click", () => jump(timestamp));
  return link;
}

function renderSpeakers(stats, colors, jump) {
  const about = stats.estimated ? "about " : "";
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
      `${about}${formatDuration(speaker.seconds)} · ${plural(speaker.words, "word")} · ${plural(speaker.questions, "question")}`,
    );
    const item = el(
      "li",
      "",
      el("div", "name", swatch("span", colors.get(speaker.name), "dot"), el("span", "", speaker.name)),
      el("div", "percent", `${speaker.percent}%`),
      detail,
    );
    if (speaker.monologue) {
      item.append(
        el(
          "div",
          "detail",
          `Longest monologue: ${about}${formatDuration(speaker.monologue.seconds)}, from `,
          linkTo(speaker.monologue.timestamp, jump),
        ),
      );
    }
    list.append(item);
  }
  return el(
    "section",
    "",
    el("div", "heading", el("h2", "", "Talk time"), el("span", "", `${about}${formatDuration(stats.talkSeconds)} of speech`)),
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

/** A titled list of transcript moments, each a link to its line. */
function renderMoments(title, moments, jump) {
  const list = el("ul", "questions");
  for (const moment of moments) {
    const row = el(
      "button",
      "question",
      el("time", "", formatClock(moment.timestamp)),
      el("span", "", el("span", "who", `${moment.who}: `), moment.text),
    );
    row.type = "button";
    row.title = "Show in transcript";
    row.addEventListener("click", () => jump(moment.timestamp));
    list.append(el("li", "", row));
  }
  return el(
    "section",
    "",
    el("div", "heading", el("h2", "", title), el("span", "", String(moments.length))),
    list,
  );
}

function renderVoice(stats, voice, colors) {
  const table = el("table", "voice");
  const head = el("tr");
  for (const [label, hint] of [
    ["", ""],
    ["Pace", "Words per minute of actual speech, without pauses"],
    ["Intonation", "How much the pitch moves, compared line by line"],
    ["Replies in", "Usual pause before answering the other side"],
    ["Cuts in", "Times they started over someone who then stopped"],
  ]) {
    const cell = el("th", "", label);
    cell.scope = "col";
    cell.title = hint;
    head.append(cell);
  }
  table.append(el("thead", "", head));
  const body = el("tbody");
  for (const { name } of stats.speakers) {
    const measured = voice.speakers[name];
    if (!measured) continue;
    const { wordsPerMinute, pitchVariation, replySeconds } = measured;
    const label = el("th", "", el("div", "name", swatch("span", colors.get(name), "dot"), el("span", "", name)));
    label.scope = "row";
    const intonation = el("td", "", pitchVariation === null ? "-" : describeIntonation(pitchVariation));
    if (pitchVariation !== null) intonation.title = `${pitchVariation.toFixed(1)} semitones`;
    body.append(
      el(
        "tr",
        "",
        label,
        el("td", "", wordsPerMinute === null ? "-" : `${wordsPerMinute} wpm`),
        intonation,
        el("td", "", replySeconds === null ? "-" : `${replySeconds.toFixed(1)} sec`),
        el("td", "", String(voice.interruptions.filter(({ by }) => by === name).length)),
      ),
    );
  }
  table.append(body);
  return el("section", "", el("h2", "", "Voice"), table);
}

/** The offer to analyze, or why it is not possible. */
function renderVoiceOffer(call, stats) {
  if (!call.hasAudio) {
    return el("section", "", el("h2", "", "Voice"), el("p", "empty", "This call has no saved audio to analyze."));
  }
  const status = el("p", "empty", "Pace, intonation, interruptions and exact talk time, on this Mac.");
  status.setAttribute("role", "status");
  const button = el("button", "sp-btn", "Analyze voice");
  button.type = "button";
  button.addEventListener("click", async () => {
    const request = latest;
    button.disabled = true;
    status.textContent = "Listening to the recording...";
    try {
      const voice = await measureVoice(call, stats, () => request !== latest);
      if (request !== latest) return;
      await saveVoice(call, voice);
      if (request === latest) render(call, voice);
    } catch (err) {
      if (request !== latest) return;
      button.disabled = false;
      const message = String(err?.message ?? err);
      status.textContent = message.includes("ERR_AUDIO_NOT_GRANTED")
        ? "Turn on Allow reading call audio for Talk Stats in Settings > Plugins, then try again."
        : `Could not analyze the recording: ${message}`;
    }
  });
  return el("section", "", el("h2", "", "Voice"), el("div", "offer", status, button));
}

/** Lets the page breathe. Timers would stall for seconds while the window is covered. */
function nextTask() {
  return new Promise((resolve) => {
    const { port1, port2 } = new MessageChannel();
    port1.onmessage = () => {
      port1.close();
      resolve();
    };
    port2.postMessage(null);
  });
}

async function measureVoice(call, stats, cancelled) {
  const pause = async () => {
    await nextTask();
    if (cancelled()) throw new Error("cancelled");
  };
  const audio = await simstim.calls.getAudio(call.path);
  if (!audio) throw new Error("this call has no saved audio");
  const response = await fetch(audio.url);
  if (!response.ok) throw new Error(`the audio could not be read (${response.status})`);
  const encoded = await response.arrayBuffer();
  await pause();
  // The offline context resamples while decoding; nothing is played.
  const decoded = await new OfflineAudioContext(2, 1, SAMPLE_RATE).decodeAudioData(encoded);
  await pause();
  if (decoded.numberOfChannels < 2) throw new Error("the recording is not stereo, so speakers cannot be told apart");
  return analyzeVoice({
    left: decoded.getChannelData(0),
    right: decoded.getChannelData(1),
    sampleRate: decoded.sampleRate,
    lines: stats.lines,
    pause,
  });
}

/** Changes with the transcript, so an edited or improved one is measured again. */
function cacheId(call) {
  let hash = 0x811c9dc5;
  for (const char of call.transcript) hash = Math.imul(hash ^ char.codePointAt(0), 0x01000193) >>> 0;
  return `${call.path}#${call.transcript.length}#${hash.toString(16)}`;
}

async function loadCache() {
  const saved = await simstim.storage.get(CACHE_KEY);
  return Array.isArray(saved) ? saved : [];
}

async function loadVoice(call) {
  return (await loadCache()).find((entry) => entry.id === cacheId(call))?.voice ?? null;
}

async function saveVoice(call, voice) {
  const others = (await loadCache()).filter((entry) => !entry.id.startsWith(`${call.path}#`));
  await simstim.storage.set(CACHE_KEY, [...others, { id: cacheId(call), voice }].slice(-CACHE_LIMIT));
}

function render(call, voice) {
  root.replaceChildren();
  if (!call) return root.append(el("p", "empty", "Open a call to see its stats."));
  if (call.isRecording) return root.append(el("p", "empty", "Stats appear when the recording stops."));
  const stats = computeStats(call.transcript, voice?.seconds);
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
  root.append(
    renderSpeakers(stats, colors, jump),
    renderTimeline(stats, colors, total, jump),
    voice ? renderVoice(stats, voice, colors) : renderVoiceOffer(call, stats),
  );
  const moment = (index, who) => {
    const line = stats.lines[index];
    return { timestamp: line.timestamp, text: line.text, who: who ?? line.speaker };
  };
  const sections = [
    ["Liveliest moments", (voice?.lively ?? []).map((index) => moment(index))],
    ["Interruptions", (voice?.interruptions ?? []).map(({ line, by, of }) => moment(line, `${by} over ${of}`))],
    ["Questions", stats.questions.map((question) => ({ ...question, who: question.speaker }))],
  ];
  for (const [title, moments] of sections) {
    if (moments.length > 0) root.append(renderMoments(title, moments, jump));
  }
}

let latest = 0;
async function refresh() {
  // Switching calls quickly must not let a slower, older read win.
  const request = ++latest;
  try {
    const call = await simstim.calls.getCurrent();
    const voice = call && !call.isRecording ? await loadVoice(call) : null;
    if (request === latest) render(call, voice);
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
