import { describe, expect, it } from "vitest";
// @ts-expect-error Community plugins are plain JavaScript without type definitions.
import { computeStats, formatClock, formatDuration, parseLines } from "../../../../plugins/talk-stats/stats.js";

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
