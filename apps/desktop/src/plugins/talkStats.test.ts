import { describe, expect, it } from "vitest";
// @ts-expect-error Community plugins are plain JavaScript without type definitions.
import { computeStats, formatClock, formatDuration, parseLines } from "../../../../plugins/talk-stats/stats.js";
// @ts-expect-error Community plugins are plain JavaScript without type definitions.
import { analyzeVoice } from "../../../../plugins/talk-stats/voice.js";

const chars = (count: number) => "word ".repeat(count / 5).trim().padEnd(count, "s");

describe("talk-stats plugin", () => {
  it("parses speaker lines, custom labels and continuation lines", () => {
    const lines = parseLines("[00:00:04] Me: Hello.\n[01:02:03] Anna K.: At 10:30: yes.\nAnd more.\n");
    expect(lines).toMatchObject([
      { start: 4, speaker: "Me", text: "Hello." },
      { start: 3723, timestamp: "01:02:03", speaker: "Anna K.", text: "At 10:30: yes. And more." },
    ]);
  });

  it("times a line by the gap to the next one, within a plausible speaking speed", () => {
    // 180 characters: 8.2 s at the fastest, 15 s at the slowest.
    const text = chars(180);
    const { lines } = computeStats(
      `[00:00:00] Me: ${text}\n[00:00:10] Them: ${text}\n[00:00:12] Me: ${text}\n[00:05:00] Them: ${text}`,
    );
    expect(lines.map((line: { seconds: number }) => Math.round(line.seconds))).toEqual([10, 8, 15, 15]);
  });

  it("orders speakers by talk time and always adds shares up to 100%", () => {
    const { speakers } = computeStats(
      `[00:00:00] A: ${chars(60)}\n[00:01:00] B: ${chars(60)}\n[00:02:00] C: ${chars(60)}\n[00:03:00] C: ${chars(60)}`,
    );
    expect(speakers[0].name).toBe("C");
    expect(speakers.reduce((sum: number, s: { percent: number }) => sum + s.percent, 0)).toBe(100);
  });

  it("keeps a monologue going through a short acknowledgement but not a reply", () => {
    const { speakers } = computeStats(
      [
        `[00:00:00] Me: ${chars(120)}`,
        "[00:00:10] Them: Yeah, right.",
        `[00:00:11] Me: ${chars(120)}`,
        "[00:00:30] Them: No, that is not what we agreed.",
        `[00:01:00] Me: ${chars(120)}`,
      ].join("\n"),
    );
    const me = speakers.find((s: { name: string }) => s.name === "Me");
    expect(me.monologue.timestamp).toBe("00:00:00");
    expect(Math.round(me.monologue.seconds)).toBe(20);
  });

  it("finds questions without splitting numbers, in any script", () => {
    const { questions, speakers } = computeStats(
      "[00:00:01] Me: Fine. Does it cost 3.5 dollars? Great! Really?\n[00:00:09] Them: Когда созвон? 什么时候？好的。",
    );
    expect(questions.map((q: { text: string }) => q.text)).toEqual([
      "Does it cost 3.5 dollars?", "Really?", "Когда созвон?", "什么时候？",
    ]);
    expect(speakers.find((s: { name: string }) => s.name === "Me").questions).toBe(2);
  });

  it("returns nothing for an empty or unlabeled transcript", () => {
    expect(computeStats("").speakers).toEqual([]);
    expect(computeStats("just text").speakers).toEqual([]);
  });

  it("formats durations and clocks", () => {
    expect([0.2, 45, 59.7, 88, 700, 3600, 3900].map(formatDuration)).toEqual(["1 sec", "45 sec", "1 min", "1 min 30 sec", "12 min", "1 h", "1 h 5 min"]);
    expect([formatClock("00:02:05"), formatClock("01:02:05")]).toEqual(["2:05", "1:02:05"]);
  });
});

const RATE = 8000;

/** Adds a voice-like tone whose pitch swings by `swing` semitones around `hz`. */
function speak(channel: Float32Array, from: number, to: number, hz: number, swing: number, gain = 0.3) {
  let phase = 0;
  for (let i = Math.round(from * RATE); i < Math.min(channel.length, Math.round(to * RATE)); i += 1) {
    phase += (2 * Math.PI * hz * 2 ** ((swing * Math.sin((2 * Math.PI * i) / RATE)) / 12)) / RATE;
    channel[i] += gain * (Math.sin(phase) + 0.5 * Math.sin(2 * phase) + 0.3 * Math.sin(3 * phase)) * 0.5;
  }
}

/** Me and Them take turns of 5 s with 1 s between, except that Me cuts into Them's second turn. */
function twoVoiceCall(leak: number) {
  const left = new Float32Array(62 * RATE).map((_, i) => 0.001 * Math.sin(i * i));
  const right = new Float32Array(left.length);
  const lines: string[] = [];
  for (let turn = 0; turn < 10; turn += 1) {
    const cutsIn = turn === 4;
    const from = 1 + turn * 6 - (cutsIn ? 2 : 0);
    const me = turn % 2 === 0;
    speak(me ? left : right, from, 1 + turn * 6 + 5, me ? 110 : 200, me ? 0 : 5);
    lines.push(`[00:00:${String(from).padStart(2, "0")}] ${me ? "Me" : "Them"}: ${chars(60)}`);
  }
  const delay = 0.05 * RATE;
  for (let i = delay; i < left.length; i += 1) left[i] += leak * right[i - delay];
  return { left, right, lines: computeStats(lines.join("\n")).lines };
}

describe("talk-stats voice analysis", () => {
  it.each([0, 0.3])("measures both speakers with a speaker leak of %s", async (leak) => {
    const { left, right, lines } = twoVoiceCall(leak);
    const voice = await analyzeVoice({ left, right, lines, sampleRate: RATE });
    const measured = computeStats(
      lines.map((l: { timestamp: string; speaker: string; text: string }) => `[${l.timestamp}] ${l.speaker}: ${l.text}`).join("\n"),
      voice.seconds,
    );
    expect(measured.estimated).toBe(false);
    const secondsOf = (name: string) => measured.speakers.find((s: { name: string }) => s.name === name).seconds;
    expect(secondsOf("Me")).toBeGreaterThan(26);
    expect(secondsOf("Me")).toBeLessThan(28);
    expect(secondsOf("Them")).toBeGreaterThan(24.5);
    expect(secondsOf("Them")).toBeLessThan(26);

    expect(voice.speakers.Me.pitchVariation).toBeLessThan(0.5);
    // A sine swing of 5 semitones deviates by 5 / sqrt(2) = 3.5 on average.
    expect(voice.speakers.Them.pitchVariation).toBeGreaterThan(3);
    expect(voice.speakers.Them.pitchVariation).toBeLessThan(4);
    expect(voice.speakers.Them.replySeconds).toBeCloseTo(1, 0);
    expect(voice.interruptions).toEqual([{ by: "Me", of: "Them", line: 4 }]);
  });

  it("tells renamed speakers apart by the channel they are heard on", async () => {
    const { left, right, lines } = twoVoiceCall(0.3);
    const renamed = lines.map((line: { speaker: string }) => ({ ...line, speaker: line.speaker === "Me" ? "Alex" : "Anna" }));
    const voice = await analyzeVoice({ left, right, lines: renamed, sampleRate: RATE });
    expect(voice.speakers.Alex.pitchVariation).toBeLessThan(0.5);
    expect(voice.speakers.Anna.pitchVariation).toBeGreaterThan(3);
  });

  it("reports nothing measured for silence, and stops when cancelled", async () => {
    const { left, right, lines } = twoVoiceCall(0);
    const silent = new Float32Array(left.length);
    const voice = await analyzeVoice({ left: silent, right: silent, lines, sampleRate: RATE });
    expect(voice.seconds.every((value: number) => value === 0)).toBe(true);
    expect(voice.speakers).toEqual({});
    const pause = () => Promise.reject(new Error("cancelled"));
    await expect(analyzeVoice({ left, right, lines, sampleRate: RATE, pause })).rejects.toThrow("cancelled");
  });
});
