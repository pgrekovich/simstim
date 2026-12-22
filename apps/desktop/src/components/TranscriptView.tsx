import { Fragment, memo, useCallback, useEffect, useMemo, useRef, type ReactNode } from "react";
import { Card } from "@/components/ui/card";

/**
 * Matches the `[hh:mm:ss] Who: text` format `session::format_line` emits, as
 * well as speaker names written by plugins or hand edits (e.g. `Alex`).
 */
const LINE_PATTERN = /^\[(\d{2}:\d{2}:\d{2})]\s+([^:\[\]\r\n]{1,48}):\s?(.*)$/;

interface ParsedLine {
  raw: string;
  timestamp?: string;
  speaker?: string;
  text?: string;
}

function parseLine(raw: string): ParsedLine {
  const match = LINE_PATTERN.exec(raw);
  if (!match) return { raw };
  const [, timestamp, rawSpeaker, text] = match;
  const speaker = rawSpeaker.trim();
  if (!speaker) return { raw };
  return { raw, timestamp, speaker, text };
}

export interface TranscriptMatch {
  lineIndex: number;
  start: number;
  end: number;
}

/** Plain, case-insensitive matches over finalized spoken text. */
export function findTranscriptMatches(lines: string[], query: string): TranscriptMatch[] {
  const needle = query.trim();
  if (needle === "") return [];
  const escaped = needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

  const matches: TranscriptMatch[] = [];
  lines.forEach((raw, lineIndex) => {
    const parsed = parseLine(raw);
    const text = parsed.text ?? raw;
    for (const match of text.matchAll(new RegExp(escaped, "giu"))) {
      const start = match.index;
      matches.push({ lineIndex, start, end: start + match[0].length });
    }
  });
  return matches;
}

function highlightedText(
  text: string,
  lineIndex: number,
  matches: TranscriptMatch[],
  activeMatchIndex: number,
): ReactNode {
  const lineMatches = matches
    .map((match, matchIndex) => ({ match, matchIndex }))
    .filter(({ match }) => match.lineIndex === lineIndex);
  if (lineMatches.length === 0) return text;

  const parts: ReactNode[] = [];
  let cursor = 0;
  lineMatches.forEach(({ match, matchIndex }) => {
    if (match.start > cursor) parts.push(text.slice(cursor, match.start));
    const active = matchIndex === activeMatchIndex;
    parts.push(
      <mark
        key={`${match.start}:${match.end}`}
        data-current-match={active ? "true" : undefined}
        className={
          active
            ? "rounded-[3px] bg-[#FFCC00] px-0.5 text-black"
            : "rounded-[3px] bg-[rgb(255_204_0_/_35%)] px-0.5 text-inherit"
        }
      >
        {text.slice(match.start, match.end)}
      </mark>,
    );
    cursor = match.end;
  });
  if (cursor < text.length) parts.push(text.slice(cursor));
  return parts;
}

/** Parses a `hh:mm:ss` timestamp (as `parseLine` extracts it) into whole seconds. */
function timestampToSeconds(timestamp: string): number {
  const [hours, minutes, seconds] = timestamp.split(":").map(Number);
  return hours * 3600 + minutes * 60 + seconds;
}

interface TurnItem {
  /** Index into the original `lines` array: keys find-match highlighting and refs. */
  index: number;
  timestamp: string;
  text: string;
}

type Block =
  | { kind: "raw"; index: number; raw: string }
  | { kind: "turn"; speaker: string; items: TurnItem[] };

/**
 * Group consecutive chunks from one speaker for display. Keep each chunk's
 * own timestamp and seek target; the file remains one entry per chunk.
 * Unparseable lines remain visible.
 *
 */
function groupIntoBlocks(lines: string[]): Block[] {
  const blocks: Block[] = [];
  lines.forEach((raw, index) => {
    const parsed = parseLine(raw);
    if (!parsed.timestamp || !parsed.speaker) {
      blocks.push({ kind: "raw", index, raw });
      return;
    }
    const item: TurnItem = { index, timestamp: parsed.timestamp, text: parsed.text ?? "" };
    const last = blocks[blocks.length - 1];
    if (last && last.kind === "turn" && last.speaker === parsed.speaker) {
      last.items.push(item);
    } else {
      blocks.push({ kind: "turn", speaker: parsed.speaker, items: [item] });
    }
  });
  return blocks;
}

interface TranscriptViewProps {
  lines: string[];
  /**
   * Live (not-yet-finalized) draft text per channel, from the
   * `transcript-interim` event. Only meaningful for the session currently
   * being recorded; omit (or pass empty strings) for a static/inactive
   * session. Rendered dimmed+italic after the finalized `lines`, one per
   * channel, cleared by the caller on the event's empty-text signal.
   */
  interimMe?: string;
  interimThem?: string;
  /**
 * Click-to-seek: called with the offset (in seconds) parsed from a finalized
 * line's `[hh:mm:ss]` timestamp when that line is clicked or activated via
 * keyboard. Lines only become interactive (rendered as a real `<button>`,
 * not a plain `<p>`) when this is provided -- the caller only passes it once
 * an `<audio>` element exists to seek (i.e. the session has an audio file).
 * A line with no recognizable timestamp (falls through `parseLine`'s regex)
 * and the interim/draft lines below are never seekable, regardless of this
 * prop: there is no offset to seek to for either.
 *
 */
  onSeek?: (offsetSecs: number) => void;
  matches?: TranscriptMatch[];
  activeMatchIndex?: number;
  /**
 * Scroll-to-citation: centers the transcript on the line nearest `timestamp`
 * when `id` changes (the same monotonic-id recipe as
 * `TranscriptFindRequest`). Nearest, not exact: a chat citation's second
 * usually names a real line, but a re-transcribe between the answer and the
 * click can shift timestamps slightly.
 *
 */
  jumpRequest?: { id: number; timestamp: string } | null;
}

/**
 * The index of the parseable line whose timestamp is nearest to `timestamp`
 * (ties go to the earlier line), or -1 when no line parses at all.
 */
export function nearestLineIndex(lines: string[], timestamp: string): number {
  const target = timestampToSeconds(timestamp);
  let best = -1;
  let bestDistance = Number.POSITIVE_INFINITY;
  lines.forEach((raw, index) => {
    const parsed = parseLine(raw);
    if (!parsed.timestamp) return;
    const distance = Math.abs(timestampToSeconds(parsed.timestamp) - target);
    if (distance < bestDistance) {
      best = index;
      bestDistance = distance;
    }
  });
  return best;
}

/**
 * Render each speaker turn as a paragraph with a label in the left gutter.
 * Individual chunks keep timestamp tooltips and seek targets.
 *
 */
function TurnRow({
  speaker,
  draft = false,
  children,
}: {
  speaker: string;
  draft?: boolean;
  children: ReactNode;
}) {
  return (
    // Align labels and transcript text by baseline so different font sizes remain
    // aligned. content-visibility lets the browser skip layout and paint of
    // turns far off screen: a two-hour call is thousands of chunks.
    <div className="grid grid-cols-[minmax(44px,auto)_minmax(0,1fr)] items-baseline gap-x-3 [contain-intrinsic-size:auto_48px] [content-visibility:auto]">
      <div className="max-w-[112px] text-right">
        <span
          title={speaker.length > 8 ? speaker : undefined}
          className={
            speaker !== "Me"
              ? "block truncate text-[11.5px] font-semibold leading-[1.4] text-[var(--voice-remote-foreground)]"
              : "block truncate text-[11.5px] font-semibold leading-[1.4] text-foreground"
          }
        >
          {speaker}
        </span>
      </div>
      <p
        className={
          draft
            ? "whitespace-pre-wrap text-[15px] italic leading-[1.55] text-muted-foreground"
            : "whitespace-pre-wrap text-[15px] leading-[1.55] text-foreground"
        }
      >
        {children}
      </p>
    </div>
  );
}

/**
 * One transcript block. Memoized so interim text, the hearing readout and
 * typing in the notes pane re-render only the blocks whose inputs changed:
 * the grouped block objects are stable between finalized lines.
 */
const TranscriptBlock = memo(function TranscriptBlock({
  block,
  matches,
  activeMatchIndex,
  onSeek,
  registerLine,
}: {
  block: Block;
  matches: TranscriptMatch[];
  activeMatchIndex: number;
  onSeek?: (offsetSecs: number) => void;
  registerLine: (index: number, element: HTMLElement | null) => void;
}) {
  if (block.kind === "raw") {
    return (
      <p
        ref={(element) => registerLine(block.index, element)}
        className="whitespace-pre-wrap text-[15px] leading-[1.55] text-foreground"
      >
        {highlightedText(block.raw, block.index, matches, activeMatchIndex)}
      </p>
    );
  }
  return (
    <TurnRow speaker={block.speaker}>
      {/* One flowing paragraph per turn; every ASR chunk inside
          stays its own seekable fragment, its timestamp on the
          native tooltip. */}
      {block.items.map((item, j) => {
        const body = highlightedText(item.text, item.index, matches, activeMatchIndex);
        return (
          <Fragment key={item.index}>
            {j > 0 && " "}
            {onSeek ? (
              // A span, not a <button>: buttons are atomic inline
              // boxes and can never break across lines, so a
              // long chunk would push the next one onto its own
              // line instead of flowing like words.
              <span
                ref={(element) => registerLine(item.index, element)}
                role="button"
                tabIndex={0}
                title={item.timestamp}
                onClick={() => {
                  // A drag to select words ends in a click too;
                  // copying a passage must never start playback.
                  if (window.getSelection()?.toString()) return;
                  onSeek(timestampToSeconds(item.timestamp));
                }}
                onKeyDown={(event) => {
                  if (event.key === "Enter" || event.key === " ") {
                    event.preventDefault();
                    onSeek(timestampToSeconds(item.timestamp));
                  }
                }}
                className="-mx-0.5 cursor-pointer rounded-[4px] px-0.5 transition-colors [box-decoration-break:clone] hover:bg-primary/10 focus-visible:outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50"
              >
                {body}
              </span>
            ) : (
              <span ref={(element) => registerLine(item.index, element)} title={item.timestamp}>
                {body}
              </span>
            )}
          </Fragment>
        );
      })}
    </TurnRow>
  );
});

export function TranscriptView({
  lines,
  interimMe,
  interimThem,
  onSeek,
  matches = [],
  activeMatchIndex = -1,
  jumpRequest = null,
}: TranscriptViewProps) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const lineRefs = useRef<Array<HTMLElement | null>>([]);
  // Tracks whether the user was scrolled to the bottom right before this
  // render's lines changed. Auto-scroll only replays that intent: it never
  // yanks the view back down if the user has scrolled up to read history.
  const wasAtBottomRef = useRef(true);
  const isEmpty = lines.length === 0 && !interimMe && !interimThem;
  // Grouped once per change of the finalized lines, not on every interim
  // update (up to several a second while both sides talk).
  const blocks = useMemo(() => groupIntoBlocks(lines), [lines]);
  const registerLine = useCallback((index: number, element: HTMLElement | null) => {
    lineRefs.current[index] = element;
  }, []);

  function handleScroll() {
    const el = scrollRef.current;
    if (!el) return;
    const distanceFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
    wasAtBottomRef.current = distanceFromBottom < 24;
  }

  useEffect(() => {
    const el = scrollRef.current;
    if (!el || !wasAtBottomRef.current) return;
    el.scrollTop = el.scrollHeight;
  }, [lines, interimMe, interimThem]);

  useEffect(() => {
    const match = matches[activeMatchIndex];
    if (!match) return;
    wasAtBottomRef.current = false;
    const line = lineRefs.current[match.lineIndex];
    if (line && typeof line.scrollIntoView === "function") {
      line.scrollIntoView({ block: "center" });
    }
  }, [activeMatchIndex, matches]);

  const handledJumpRef = useRef(0);
  useEffect(() => {
    if (!jumpRequest || handledJumpRef.current === jumpRequest.id) return;
    handledJumpRef.current = jumpRequest.id;
    const index = nearestLineIndex(lines, jumpRequest.timestamp);
    if (index === -1) return;
    wasAtBottomRef.current = false;
    const line = lineRefs.current[index];
    if (line && typeof line.scrollIntoView === "function") {
      line.scrollIntoView({ block: "center" });
    }
  }, [jumpRequest, lines]);

  return (
    <Card className="min-h-0 flex-1 flex-col overflow-hidden border-0 bg-transparent p-0 shadow-none">
      <div ref={scrollRef} onScroll={handleScroll} className="h-full overflow-y-auto px-6 pb-5 pt-[6px]">
        {isEmpty ? (
          <p className="flex h-full items-center justify-center text-center text-[14px] text-muted-foreground">
            The transcript will appear here.
          </p>
        ) : (
          <div className="flex flex-col gap-[14px]">
            {blocks.map((block) => (
              <TranscriptBlock
                key={block.kind === "raw" ? block.index : block.items[0].index}
                block={block}
                matches={matches}
                activeMatchIndex={activeMatchIndex}
                onSeek={onSeek}
                registerLine={registerLine}
              />
            ))}
            {interimMe && (
              <TurnRow speaker="Me" draft>
                {interimMe}
              </TurnRow>
            )}
            {interimThem && (
              <TurnRow speaker="Them" draft>
                {interimThem}
              </TurnRow>
            )}
          </div>
        )}
      </div>
    </Card>
  );
}
