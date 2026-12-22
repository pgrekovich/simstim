/**
 * Voice measurements from the saved recording: no SDK and no DOM.
 *
 * The left channel is the microphone, the right one everybody else. The
 * microphone also hears the speakers when there are no headphones, so energy
 * alone cannot tell who talks. The transcript can: its echo is already removed.
 * Sound counts as speech only near a line of that channel, and on the
 * microphone only when it is louder than the measured leak from the speakers.
 */

/** Enough for pitch and loudness, and an hour of stereo stays near 230 MB. */
export const SAMPLE_RATE = 8000;

const HOP_SECS = 0.02;
const FRAME_SECS = 0.04;
const SILENT_DB = -90;
const QUIETEST_SPEECH_DB = -60;

// A line's speech may start a little before its rounded timestamp and cannot
// last longer than very slow talking would.
const LEAD_SECS = 0.5;
const SLOWEST_CHARS_PER_SEC = 7;
const TAIL_SECS = 1.5;

const JOIN_GAP_SECS = 0.3;
const TURN_GAP_SECS = 1.2;
const LEAK_MARGIN_DB = 6;
/** The speakers reach the microphone late, and the room rings on after them. */
const LEAK_TAIL_SECS = 0.3;

const MIN_PITCH_HZ = 70;
const MAX_PITCH_HZ = 400;
const PITCH_CLARITY = 0.55;

const WINDOW_SECS = 10;

function percentile(sorted, fraction) {
  return sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * fraction))];
}

function median(values) {
  return percentile([...values].sort((a, b) => a - b), 0.5);
}

function loudness(samples, sampleRate) {
  const hop = Math.round(HOP_SECS * sampleRate);
  const size = Math.round(FRAME_SECS * sampleRate);
  const frames = new Float32Array(Math.max(0, Math.floor((samples.length - size) / hop) + 1));
  for (let f = 0; f < frames.length; f += 1) {
    let sum = 0;
    for (let i = f * hop, end = i + size; i < end; i += 1) sum += samples[i] * samples[i];
    frames[f] = sum > 0 ? Math.max(SILENT_DB, 10 * Math.log10(sum / size)) : SILENT_DB;
  }
  return frames;
}

/** The level above which a channel carries sound rather than room noise. */
function speechThreshold(levels) {
  const sorted = Float32Array.from(levels).sort();
  const noise = percentile(sorted, 0.1);
  const loud = percentile(sorted, 0.99);
  return Math.max(QUIETEST_SPEECH_DB, Math.min(noise + 10, loud - 12), loud - 32);
}

/** Half the sample rate: plenty for pitch, and four times less work. */
function halve(samples) {
  const half = new Float32Array(samples.length >> 1);
  for (let i = 0; i < half.length; i += 1) half[i] = (samples[2 * i] + samples[2 * i + 1]) / 2;
  return half;
}

/** Pitch in Hz by normalized autocorrelation, or 0 for noise and consonants. */
function pitchAt(samples, start, size, sampleRate) {
  const shortest = Math.floor(sampleRate / MAX_PITCH_HZ);
  const longest = Math.ceil(sampleRate / MIN_PITCH_HZ);
  if (start + size + longest >= samples.length) return 0;
  const scores = new Float32Array(longest + 1);
  let best = 0;
  let base = 0;
  for (let i = 0; i < size; i += 1) base += samples[start + i] ** 2;
  let shifted = 0;
  for (let i = 0; i < size; i += 1) shifted += samples[start + shortest + i] ** 2;
  for (let lag = shortest; lag <= longest; lag += 1) {
    let product = 0;
    for (let i = 0; i < size; i += 1) product += samples[start + i] * samples[start + lag + i];
    scores[lag] = product / (Math.sqrt(base * shifted) + 1e-12);
    if (scores[lag] > best) best = scores[lag];
    shifted += samples[start + lag + size] ** 2 - samples[start + lag] ** 2;
  }
  if (best < PITCH_CLARITY) return 0;
  // The first strong peak: later ones are the same voice an octave too low.
  for (let lag = shortest + 1; lag < longest; lag += 1) {
    if (scores[lag] >= best * 0.9 && scores[lag] >= scores[lag - 1] && scores[lag] >= scores[lag + 1]) {
      const curve = scores[lag - 1] - 2 * scores[lag] + scores[lag + 1];
      const shift = curve === 0 ? 0 : (0.5 * (scores[lag - 1] - scores[lag + 1])) / curve;
      return sampleRate / (lag + shift);
    }
  }
  return 0;
}

/** Which line each frame may belong to on a channel, or -1. Later lines win. */
function lineWindows(lines, frameCount) {
  const owner = new Int32Array(frameCount).fill(-1);
  for (const line of lines) {
    const from = Math.max(0, Math.floor((line.start - LEAD_SECS) / HOP_SECS));
    const until = line.start + 1 + line.text.length / SLOWEST_CHARS_PER_SEC + TAIL_SECS;
    owner.fill(line.index, from, Math.min(frameCount, Math.ceil(until / HOP_SECS)));
  }
  return owner;
}

/** True for speakers recorded by the microphone. Renamed labels are matched by sound. */
function microphoneSpeakers(lines, remoteLevels, remoteThreshold) {
  const votes = new Map();
  for (const line of lines) {
    const from = Math.floor(line.start / HOP_SECS);
    const to = Math.min(remoteLevels.length, from + Math.ceil(Math.min(4, 1 + line.seconds) / HOP_SECS));
    let heard = 0;
    for (let f = from; f < to; f += 1) if (remoteLevels[f] > remoteThreshold) heard += 1;
    const vote = votes.get(line.speaker) ?? { remote: 0, total: 0 };
    vote.total += 1;
    if (to > from && heard / (to - from) > 0.35) vote.remote += 1;
    votes.set(line.speaker, vote);
  }
  return new Set(
    [...votes]
      .filter(([name, vote]) => name === "Me" || (name !== "Them" && vote.remote / vote.total < 0.5))
      .map(([name]) => name),
  );
}

/** The loudest recent level, so a late echo is still compared with its source. */
function holdPeaks(levels) {
  const tail = Math.round(LEAK_TAIL_SECS / HOP_SECS);
  return levels.map((_, f) => {
    let peak = SILENT_DB;
    for (let i = Math.max(0, f - tail); i <= f; i += 1) if (levels[i] > peak) peak = levels[i];
    return peak;
  });
}

/**
 * How loud the speakers are in the microphone relative to the system audio, or
 * null with headphones. People mostly take turns, so a microphone that is busy
 * most of the time the other side talks is hearing the speakers.
 */
function measureLeak(mic, remote, micThreshold, remoteThreshold) {
  const differences = [];
  let remoteFrames = 0;
  for (let f = 0; f < mic.length; f += 1) {
    if (remote[f] <= remoteThreshold) continue;
    remoteFrames += 1;
    if (mic[f] > micThreshold) differences.push(mic[f] - remote[f]);
  }
  if (differences.length < remoteFrames * 0.4 || differences.length * HOP_SECS < 2) return null;
  return percentile(differences.sort((a, b) => a - b), 0.75);
}

/** Speech as `{ from, to, line }` in seconds, with short gaps inside words closed. */
function speechSpans(owner, isSpeech) {
  const spans = [];
  for (let f = 0; f < owner.length; f += 1) {
    if (owner[f] === -1 || !isSpeech(f)) continue;
    const time = f * HOP_SECS;
    const last = spans[spans.length - 1];
    if (last && last.line === owner[f] && time - last.to <= JOIN_GAP_SECS) last.to = time + HOP_SECS;
    else spans.push({ from: time, to: time + HOP_SECS, line: owner[f] });
  }
  return spans.filter((span) => span.to - span.from >= 0.1);
}

function mergeTurns(spans, lines) {
  const turns = [];
  for (const span of spans) {
    const { speaker } = lines[span.line];
    const last = turns[turns.length - 1];
    if (last && last.speaker === speaker && span.from - last.to <= TURN_GAP_SECS) {
      last.to = Math.max(last.to, span.to);
    } else turns.push({ speaker, from: span.from, to: span.to, line: span.line });
  }
  return turns;
}

/** Cutting in: starting over someone a second into their turn, who then gives way. */
function findInterruptions(turns, others) {
  const found = [];
  for (const turn of turns) {
    const cut = others.find(
      (other) =>
        turn.from - other.from >= 1 &&
        other.to - turn.from >= 0.3 &&
        other.to - turn.from <= 3 &&
        turn.to - other.to >= 0.5,
    );
    if (cut) found.push({ by: turn.speaker, of: cut.speaker, line: turn.line });
  }
  return found;
}

function replyTimes(turns, others) {
  const gaps = new Map();
  for (const turn of turns) {
    const before = others.findLast((other) => other.from < turn.from);
    const own = turns.findLast((other) => other.from < turn.from);
    if (!before || (own && own.to > before.to)) continue;
    const gap = turn.from - before.to;
    // Longer silences are a change of subject, not an answer.
    if (gap < 0 || gap > 5) continue;
    gaps.set(turn.speaker, [...(gaps.get(turn.speaker) ?? []), gap]);
  }
  return gaps;
}

function zScores(values) {
  const mean = values.reduce((sum, value) => sum + value, 0) / values.length;
  const deviation = Math.sqrt(values.reduce((sum, value) => sum + (value - mean) ** 2, 0) / values.length);
  return values.map((value) => (deviation > 0 ? (value - mean) / deviation : 0));
}

/** Ten-second windows where a speaker is much louder and more melodic than usual for them. */
function livelyWindows(frames) {
  const windows = new Map();
  for (const frame of frames) {
    const key = Math.floor(frame.time / WINDOW_SECS);
    const window = windows.get(key) ?? { line: frame.line, time: frame.time, levels: [], pitches: [] };
    window.levels.push(frame.level);
    if (frame.semitones !== null) window.pitches.push(frame.semitones);
    windows.set(key, window);
  }
  // Pitch is measured on every other frame.
  const full = [...windows.values()].filter(
    (window) => window.levels.length * HOP_SECS * 2 >= 4 && window.pitches.length >= 30,
  );
  if (full.length < 6) return [];
  const levels = zScores(full.map((window) => window.levels.reduce((sum, v) => sum + v, 0) / window.levels.length));
  const ranges = zScores(
    full.map((window) => {
      const sorted = window.pitches.sort((a, b) => a - b);
      return percentile(sorted, 0.9) - percentile(sorted, 0.1);
    }),
  );
  return full
    .map((window, index) => ({ line: window.line, time: window.time, score: levels[index] + ranges[index] }))
    .filter((window) => window.score >= 2);
}

/**
 * Measures the recording against `lines` from `computeStats`. `pause` is awaited
 * regularly so the page stays responsive; it may throw to cancel.
 */
export async function analyzeVoice({ left, right, sampleRate, lines, pause = async () => {} }) {
  const indexed = lines.map((line, index) => ({ ...line, index }));
  const mic = loudness(left, sampleRate);
  await pause();
  const remote = loudness(right, sampleRate);
  await pause();
  const micThreshold = speechThreshold(mic);
  const remoteThreshold = speechThreshold(remote);

  const micNames = microphoneSpeakers(indexed, remote, remoteThreshold);
  const micOwner = lineWindows(indexed.filter((line) => micNames.has(line.speaker)), mic.length);
  const remoteOwner = lineWindows(indexed.filter((line) => !micNames.has(line.speaker)), remote.length);
  const remotePeaks = holdPeaks(remote);
  const leak = measureLeak(mic, remotePeaks, micThreshold, remoteThreshold);

  const micSpans = speechSpans(
    micOwner,
    (f) =>
      mic[f] > micThreshold &&
      (leak === null || remotePeaks[f] <= remoteThreshold || mic[f] > remotePeaks[f] + leak + LEAK_MARGIN_DB),
  );
  const remoteSpans = speechSpans(remoteOwner, (f) => remote[f] > remoteThreshold);

  const seconds = indexed.map(() => 0);
  const framesBySpeaker = new Map();
  const pitchRate = sampleRate / 2;
  const size = Math.round(FRAME_SECS * pitchRate);
  let sincePause = 0;
  for (const [spans, samples, levels] of [[micSpans, left, mic], [remoteSpans, right, remote]]) {
    const half = halve(samples);
    for (const span of spans) {
      seconds[span.line] += span.to - span.from;
      const { speaker } = indexed[span.line];
      const frames = framesBySpeaker.get(speaker) ?? [];
      framesBySpeaker.set(speaker, frames);
      for (let f = Math.round(span.from / HOP_SECS); f * HOP_SECS < span.to && f < levels.length; f += 2) {
        const hz = pitchAt(half, Math.round(f * HOP_SECS * pitchRate), size, pitchRate);
        const frame = { time: f * HOP_SECS, level: levels[f], line: span.line, semitones: null };
        if (hz > 0) frame.semitones = 12 * Math.log2(hz);
        frames.push(frame);
        sincePause += 1;
        if (sincePause >= 2000) {
          sincePause = 0;
          await pause();
        }
      }
    }
  }

  const micTurns = mergeTurns(micSpans, indexed);
  const remoteTurns = mergeTurns(remoteSpans, indexed);
  const interruptions = [
    ...findInterruptions(micTurns, remoteTurns),
    ...findInterruptions(remoteTurns, micTurns),
  ].sort((a, b) => a.line - b.line);
  const replies = new Map([...replyTimes(micTurns, remoteTurns), ...replyTimes(remoteTurns, micTurns)]);

  const speakers = {};
  const lively = [];
  for (const [name, frames] of framesBySpeaker) {
    const own = indexed.filter((line) => line.speaker === name && seconds[line.index] > 0);
    const spoken = own.reduce((sum, line) => sum + seconds[line.index], 0);
    // Each line is compared with its own median, so several people sharing one
    // label do not read as one very expressive voice.
    const deviations = [];
    for (const group of pitchedByLine(frames).values()) {
      if (group.length < 15) continue;
      const middle = median(group.map((f) => f.semitones));
      for (const f of group) {
        const deviation = f.semitones - middle;
        // Beyond an octave it is a tracking error, not a voice.
        if (Math.abs(deviation) < 12) deviations.push(deviation);
      }
    }
    const gaps = replies.get(name) ?? [];
    speakers[name] = {
      wordsPerMinute: spoken >= 10 ? Math.round(own.reduce((sum, line) => sum + line.words, 0) / (spoken / 60)) : null,
      pitchVariation:
        deviations.length >= 100
          ? Math.sqrt(deviations.reduce((sum, value) => sum + value * value, 0) / deviations.length)
          : null,
      replySeconds: gaps.length >= 3 ? median(gaps) : null,
    };
    lively.push(...livelyWindows(frames));
    await pause();
  }

  const moments = [];
  for (const window of lively.sort((a, b) => b.score - a.score)) {
    if (moments.length === 3) break;
    if (moments.every((other) => Math.abs(other.time - window.time) >= 60)) moments.push(window);
  }
  return {
    seconds: seconds.map((value) => Math.round(value * 100) / 100),
    speakers,
    interruptions,
    lively: moments.sort((a, b) => a.time - b.time).map(({ line }) => line),
  };
}

function pitchedByLine(frames) {
  const groups = new Map();
  for (const frame of frames) {
    if (frame.semitones === null) continue;
    if (!groups.has(frame.line)) groups.set(frame.line, []);
    groups.get(frame.line).push(frame);
  }
  return groups;
}

/** Plain words for how much the pitch moves. Everyday speech is about 2 to 4 semitones. */
export function describeIntonation(semitones) {
  if (semitones < 2) return "even";
  return semitones < 4 ? "varied" : "very lively";
}
