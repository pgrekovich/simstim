/** Pure transcript math: no SDK and no DOM, so it can be tested on its own. */

const LINE = /^\[(\d+):(\d{2}):(\d{2})\]\s+([^:]+):\s*(.*)$/;

// Plausible speaking speeds, in characters per second. A line lasts until the
// next one starts, but never longer or shorter than these allow: the gap may
// hold a pause, and speakers may overlap.
const FAST_CHARS_PER_SEC = 22;
const SLOW_CHARS_PER_SEC = 12;

/** Replies of up to this many words ("Yeah, right") do not end a monologue. */
const INTERJECTION_WORDS = 3;

function countWords(text) {
  // Scripts without spaces (Chinese, Japanese, Thai) need real segmentation.
  if (typeof Intl.Segmenter === "function") {
    let count = 0;
    for (const part of new Intl.Segmenter(undefined, { granularity: "word" }).segment(text)) {
      if (part.isWordLike) count += 1;
    }
    return count;
  }
  return text.split(/\s+/u).filter((word) => /[\p{L}\p{N}]/u.test(word)).length;
}

function findQuestions(text) {
  // Latin punctuation ends a sentence only before a space, so "3.5" stays whole.
  return text
    .split(/(?<=[.!?…؟])\s+|(?<=[。！？])/u)
    .map((sentence) => sentence.trim())
    .filter((sentence) => /[?？؟]["'»”)]*$/u.test(sentence) && /[\p{L}\p{N}]/u.test(sentence));
}

/** Parses `[hh:mm:ss] Speaker: text` lines. Unlabeled lines continue the one above. */
export function parseLines(transcript) {
  const lines = [];
  for (const raw of transcript.split("\n")) {
    const match = LINE.exec(raw.trim());
    if (match) {
      const [, h, m, s, speaker, text] = match;
      lines.push({
        start: Number(h) * 3600 + Number(m) * 60 + Number(s),
        timestamp: `${h}:${m}:${s}`,
        speaker: speaker.trim(),
        text,
      });
    } else if (raw.trim() && lines.length > 0) {
      lines[lines.length - 1].text += ` ${raw.trim()}`;
    }
  }
  // Overlapping speech can be written slightly out of order.
  return lines.sort((a, b) => a.start - b.start);
}

function estimateSeconds(line, next) {
  const shortest = line.text.length / FAST_CHARS_PER_SEC;
  const longest = line.text.length / SLOW_CHARS_PER_SEC;
  const gap = next ? next.start - line.start : longest;
  return Math.min(longest, Math.max(shortest, gap));
}

/** Whole percentages that add up to exactly 100. */
function percentages(values) {
  const total = values.reduce((sum, value) => sum + value, 0);
  if (total === 0) return values.map(() => 0);
  const exact = values.map((value) => (value / total) * 100);
  const rounded = exact.map(Math.floor);
  const missing = 100 - rounded.reduce((sum, value) => sum + value, 0);
  exact
    .map((value, index) => ({ index, rest: value - rounded[index] }))
    .sort((a, b) => b.rest - a.rest)
    .slice(0, missing)
    .forEach(({ index }) => { rounded[index] += 1; });
  return rounded;
}

/** The longest run of one speaker's lines, as a map from speaker to run. */
function longestMonologues(lines) {
  const best = new Map();
  let run = null;
  for (const line of lines) {
    if (run && line.speaker !== run.speaker && line.words <= INTERJECTION_WORDS) continue;
    if (!run || line.speaker !== run.speaker) {
      run = { speaker: line.speaker, timestamp: line.timestamp, seconds: 0 };
    }
    run.seconds += line.seconds;
    if (run.seconds > (best.get(run.speaker)?.seconds ?? 0)) best.set(run.speaker, { ...run });
  }
  return best;
}

/** `measured` holds each line's seconds of speech from the recording, 0 where it has none. */
export function computeStats(transcript, measured = null) {
  const lines = parseLines(transcript).filter((line) => /[\p{L}\p{N}]/u.test(line.text));
  lines.forEach((line, index) => {
    line.words = countWords(line.text);
    line.seconds = measured?.[index] || estimateSeconds(line, lines[index + 1]);
  });

  const bySpeaker = new Map();
  const questions = [];
  for (const line of lines) {
    const entry = bySpeaker.get(line.speaker) ?? { name: line.speaker, seconds: 0, words: 0, questions: 0 };
    const asked = findQuestions(line.text);
    entry.seconds += line.seconds;
    entry.words += line.words;
    entry.questions += asked.length;
    bySpeaker.set(line.speaker, entry);
    for (const text of asked) questions.push({ speaker: line.speaker, timestamp: line.timestamp, text });
  }

  const monologues = longestMonologues(lines);
  const speakers = [...bySpeaker.values()].sort((a, b) => b.seconds - a.seconds);
  const shares = percentages(speakers.map((speaker) => speaker.seconds));
  return {
    speakers: speakers.map((speaker, index) => ({
      ...speaker,
      percent: shares[index],
      monologue: monologues.get(speaker.name) ?? null,
    })),
    lines,
    questions,
    estimated: !measured || lines.some((_, index) => !measured[index]),
    talkSeconds: speakers.reduce((sum, speaker) => sum + speaker.seconds, 0),
    endSeconds: lines.reduce((end, line) => Math.max(end, line.start + line.seconds), 0),
  };
}

/** "45 sec", "1 min 30 sec", "12 min", "1 h 5 min": coarser as it gets longer. */
export function formatDuration(seconds) {
  if (seconds < 59.5) return `${Math.max(1, Math.round(seconds))} sec`;
  const tens = Math.round(seconds / 10) * 10;
  if (tens < 600) return tens % 60 === 0 ? `${tens / 60} min` : `${Math.floor(tens / 60)} min ${tens % 60} sec`;
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes} min`;
  return minutes % 60 === 0 ? `${minutes / 60} h` : `${Math.floor(minutes / 60)} h ${minutes % 60} min`;
}

/** "2:05" inside the first hour, "1:02:05" after it. */
export function formatClock(timestamp) {
  const [h, m, s] = timestamp.split(":");
  return Number(h) > 0 ? `${Number(h)}:${m}:${s}` : `${Number(m)}:${s}`;
}
