import { memo, useMemo } from "react";
import { FileText, Folder, ListChecks, MessageCircleQuestion, PanelLeftClose, Search, SquarePen, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { cn, formatDuration } from "@/lib/utils";
import type { SessionMeta } from "@/lib/ipc";
import { PluginIcon } from "@/plugins/pluginIcons";
import {
  usePluginHost,
  type ResolvedPluginAction,
  type ResolvedPluginView,
} from "@/plugins/PluginHost";

interface SidebarProps {
  /** Pane width in px, owned (and persisted) by App's resize handling. */
  width?: number;
  sessions: SessionMeta[];
  selectedPath: string | null;
  /** The path currently being recorded, if any; shows a pulsing dot next to that row's title. */
  activePath: string | null;
  /**
   * Paths with machine work in flight (a re-transcribe or an enhance),
   * mapped to the lowercase status word shown under the title
   * ("transcribing" / "summarizing"). Owned by App, which watches both
   * backends' progress events; a row in this map shows the indeterminate
   * work spinner where the recording row shows its tally dot.
   */
  busyPaths?: Record<string, string>;
  onSelect: (path: string) => void;
  onNewSession: () => void;
  /** Hides the note list while preserving the selected note and recording. */
  onCollapse?: () => void;
  /**
 * Open the shared search-and-ask palette.
 *
 */
  onOpenSearch?: () => void;
  /**
 * Open the folder-wide conversation, including returning to it after viewing
 * a note.
 *
 */
  onOpenAsk?: () => void;
  /** Whether that conversation currently owns the main pane (the row is selected). */
  askActive?: boolean;
  /** Open the Open loops file in the main pane. */
  onOpenLoops?: () => void;
  /** Whether Open loops currently owns the main pane (the row is selected). */
  loopsActive?: boolean;
  /** Unchecked items in Mine and Waiting for; hidden at zero or while unknown. */
  loopsCount?: number | null;
  /** Row context menu's "Move to Trash"; App owns the confirm dialog and the IPC call. */
  onDelete: (path: string) => void;
  /** Row context menu's "Open file": the note in the system editor. */
  onOpenFile?: (path: string) => void;
  /** Row context menu's "Show in Finder". */
  onRevealInFinder?: (path: string) => void;
  /** Active `sidebar.view` plugin key (`"<pluginId>:<viewId>"`), if one owns the main pane. */
  activePluginViewKey?: string | null;
  /** Opens a `sidebar.view` plugin surface in the main pane. */
  onOpenPluginView?: (key: string) => void;
}

interface SessionGroup {
  label: string;
  sessions: SessionMeta[];
}

/** The pinned rows above the note list share one shape. */
const PINNED_ROW =
  "flex h-[34px] w-full items-center gap-2 rounded-[7px] px-2.5 text-left text-[13px] font-semibold text-foreground";
const PINNED_ROW_SELECTED = "hover:bg-primary/[0.18]";
const PINNED_ROW_IDLE = "hover:bg-foreground/[0.05] active:bg-foreground/[0.10]";

function startOfDay(date: Date): Date {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate());
}

/** "Today" / "Yesterday" / a localized short date ("Aug 13"), by local calendar day. */
function dayLabel(dateStr: string, now: Date): string {
  const d = new Date(dateStr);
  const diffDays = Math.round(
    (startOfDay(now).getTime() - startOfDay(d).getTime()) / (24 * 60 * 60 * 1000)
  );
  if (diffDays === 0) return "Today";
  if (diffDays === 1) return "Yesterday";
  return d.toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

function formatTime(dateStr: string): string {
  const d = new Date(dateStr);
  const hh = d.getHours().toString().padStart(2, "0");
  const mm = d.getMinutes().toString().padStart(2, "0");
  return `${hh}:${mm}`;
}

/**
 * Groups sessions into day buckets in the order they arrive. `list_sessions`
 * already sorts by date desc, so a single pass merging into the trailing
 * group only when its label matches is enough -- no need to re-sort or
 * collect-then-group by key, since same-day sessions are always adjacent.
 */
function groupSessions(sessions: SessionMeta[]): SessionGroup[] {
  const now = new Date();
  const groups: SessionGroup[] = [];
  for (const session of sessions) {
    const label = dayLabel(session.date, now);
    const last = groups[groups.length - 1];
    if (last && last.label === label) {
      last.sessions.push(session);
    } else {
      groups.push({ label, sessions: [session] });
    }
  }
  return groups;
}

/**
 * One note row, memoized: the list re-renders on every App render (live
 * transcript, hearing readout), and a few hundred rows each wrapped in a
 * context menu are the bulk of that work. App passes stable callbacks.
 */
const SessionRow = memo(function SessionRow({
  session,
  selected,
  recording,
  busyWord,
  onSelect,
  onDelete,
  onOpenFile,
  onRevealInFinder,
  pluginActions,
  onRunPluginAction,
}: {
  session: SessionMeta;
  selected: boolean;
  recording: boolean;
  busyWord?: string;
  onSelect: (path: string) => void;
  onDelete: (path: string) => void;
  onOpenFile?: (path: string) => void;
  onRevealInFinder?: (path: string) => void;
  pluginActions?: ResolvedPluginAction[];
  onRunPluginAction?: (pluginId: string, actionId: string, path: string) => void;
}) {
  // Recording wins over a (theoretically simultaneous) busy word: red
  // tally is the loudest state this list has.
  const busy = recording ? undefined : busyWord;
  const duration = formatDuration(session.duration_secs);
  return (
    // Offer the note actions in a context menu as well as the open-note
    // toolbar.
    <ContextMenu>
      <ContextMenuTrigger asChild>
        <div
          className={cn(
            // Notes hides the hairlines touching the selected row
            // (its tint reads as the divider); the row above loses
            // its line through the `note-row` rule in index.css.
            "note-row group relative border-b border-border last:border-b-0",
            selected && "border-transparent"
          )}
        >
          <button
            type="button"
            onClick={() => onSelect(session.path)}
            data-selected={selected ? "true" : undefined}
            className={cn(
              "h-auto w-full rounded-[7px] px-2.5 py-[7px] text-left font-normal",
              selected
                ? "text-foreground hover:bg-primary/[0.18]"
                : "text-foreground hover:bg-foreground/[0.05] active:bg-foreground/[0.10]",
              recording
                ? "flex items-center gap-2 bg-background shadow-[0_1px_2px_rgb(0_0_0/0.07)] dark:border dark:border-destructive/[0.28] dark:bg-destructive/[0.14]"
                : busy
                  ? "flex items-center gap-2"
                  : "flex flex-col gap-px"
            )}
          >
            {recording ? (
              <>
                <span
                  data-testid="recording-dot"
                  aria-hidden="true"
                  className="recording-tally size-1.5 shrink-0 rounded-full bg-destructive"
                />
                <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                  <span className="truncate text-[13px] font-semibold text-foreground">{session.title}</span>
                  <span className="text-[11px] text-destructive">recording</span>
                </span>
              </>
            ) : busy ? (
              <>
                {/* Machine work, not capture: the quiet ink work
                    spinner where the recording row has its red
                    tally, and the status word in muted mono. */}
                <span
                  data-testid="working-dot"
                  aria-hidden="true"
                  className="working-spinner size-3 shrink-0 text-muted-foreground"
                />
                <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                  <span className="truncate text-[13px] font-semibold text-inherit">{session.title}</span>
                  <span className="text-[11px] tabular-nums text-muted-foreground">{busy}</span>
                </span>
              </>
            ) : (
              <>
                <span className="w-full truncate text-[13px] font-semibold">{session.title}</span>
                <span className="text-[11px] tabular-nums text-muted-foreground">
                  {formatTime(session.date)}
                  {duration && ` · ${duration}`}
                </span>
              </>
            )}
          </button>
        </div>
      </ContextMenuTrigger>
      <ContextMenuContent>
        <ContextMenuItem onSelect={() => onOpenFile?.(session.path)}>
          <FileText />
          Open file
        </ContextMenuItem>
        <ContextMenuItem onSelect={() => onRevealInFinder?.(session.path)}>
          <Folder />
          Show in Finder
        </ContextMenuItem>
        {pluginActions && pluginActions.length > 0 && (
          <>
            <ContextMenuSeparator />
            {pluginActions.map((item) => (
              <ContextMenuItem
                key={item.key}
                disabled={recording && !item.action.allow_while_recording}
                onSelect={() => onRunPluginAction?.(item.pluginId, item.action.id, session.path)}
              >
                <PluginIcon name="puzzle" />
                {item.action.title}
              </ContextMenuItem>
            ))}
          </>
        )}
        <ContextMenuSeparator />
        {/* Same gate as the hover trash button: the recording
            session and one with machine work in flight can't
            be deleted (the backend rejects both). */}
        <ContextMenuItem disabled={recording || Boolean(busy)} onSelect={() => onDelete(session.path)}>
          <Trash2 />
          Move to Trash
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenu>
  );
});

export const Sidebar = memo(function Sidebar({
  width = 280,
  sessions,
  selectedPath,
  activePath,
  busyPaths,
  onSelect,
  onNewSession,
  onCollapse,
  onOpenSearch = () => {},
  onOpenAsk,
  askActive = false,
  onOpenLoops,
  loopsActive = false,
  loopsCount = null,
  onDelete,
  onOpenFile,
  onRevealInFinder,
  activePluginViewKey = null,
  onOpenPluginView,
}: SidebarProps) {
  const groups = useMemo(() => groupSessions(sessions), [sessions]);
  const {
    sidebarViews: hostSidebarViews,
    badges: pluginBadges,
    sessionActions: pluginActions,
    runSessionAction,
  } = usePluginHost();
  const pluginViews: ResolvedPluginView[] = onOpenPluginView ? hostSidebarViews : [];

  return (
    <aside
      style={{ width }}
      className="flex h-full shrink-0 flex-col border-r border-sidebar-border bg-sidebar text-sidebar-foreground"
    >
      {/* The window's title bar is an overlay (tauri.conf.json
          `titleBarStyle: Overlay`), so the sidebar background runs to the
          very top and the traffic lights float over this strip. It doubles
          as the drag handle for that region. */}
      <div data-tauri-drag-region className="flex h-14 shrink-0 items-center justify-start gap-0.5 pl-[88px] pr-2.5">
        <Button
          variant="ghost"
          size="icon"
          className="size-6 rounded-md text-muted-foreground hover:bg-foreground/[0.07] hover:text-foreground active:bg-foreground/[0.14]"
          aria-label="Collapse sidebar"
          title="Collapse sidebar (⌘\\)"
          onClick={onCollapse}
        >
          <PanelLeftClose className="size-[15px]" />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          className="size-6 rounded-md text-muted-foreground hover:bg-foreground/[0.07] hover:text-foreground active:bg-foreground/[0.14]"
          aria-label="Search all notes"
          title="Search (⌘K)"
          onClick={onOpenSearch}
        >
          <Search className="size-[15px]" />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          className="size-6 rounded-md text-muted-foreground hover:bg-foreground/[0.07] hover:text-foreground active:bg-foreground/[0.14]"
          aria-label="New note"
          title="New note"
          onClick={onNewSession}
        >
          <SquarePen className="size-[15px]" />
        </Button>
      </div>

      {/*
 * Keep the conversation entry above the scrolling list and show its
 * selection state.
 *
 */}
      {(onOpenAsk || onOpenLoops || pluginViews.length > 0) && (
        <div className="flex shrink-0 flex-col px-3 pt-1">
          {onOpenAsk && (
            <button
              type="button"
              onClick={onOpenAsk}
              data-selected={askActive ? "true" : undefined}
              aria-current={askActive ? "page" : undefined}
              className={cn(PINNED_ROW, askActive ? PINNED_ROW_SELECTED : PINNED_ROW_IDLE)}
            >
              <MessageCircleQuestion aria-hidden="true" className="size-[15px] shrink-0 text-primary" />
              <span className="min-w-0 flex-1 truncate">Ask your notes</span>
              {width >= 205 && (
                <span className="shrink-0 text-[11px] font-normal text-muted-foreground">⌘L</span>
              )}
            </button>
          )}
          {onOpenLoops && (
            <button
              type="button"
              onClick={onOpenLoops}
              title="Open loops (⌘T)"
              data-selected={loopsActive ? "true" : undefined}
              aria-current={loopsActive ? "page" : undefined}
              className={cn(PINNED_ROW, loopsActive ? PINNED_ROW_SELECTED : PINNED_ROW_IDLE)}
            >
              <ListChecks aria-hidden="true" className="size-[15px] shrink-0 text-primary" />
              <span className="min-w-0 flex-1 truncate">Open loops</span>
              {loopsCount !== null && loopsCount > 0 && (
                <span
                  aria-label={`${loopsCount} open`}
                  className="shrink-0 text-[11px] font-normal tabular-nums text-muted-foreground"
                >
                  {loopsCount}
                </span>
              )}
            </button>
          )}
          {pluginViews.map((item) => {
            const active = activePluginViewKey === item.key;
            const badge = pluginBadges[item.key];
            return (
              <button
                key={item.key}
                type="button"
                onClick={() => onOpenPluginView?.(item.key)}
                data-selected={active ? "true" : undefined}
                aria-current={active ? "page" : undefined}
                className={cn(PINNED_ROW, active ? PINNED_ROW_SELECTED : PINNED_ROW_IDLE)}
              >
                <PluginIcon name={item.view.icon} className="size-[15px] shrink-0 text-primary" />
                <span className="min-w-0 flex-1 truncate">{item.view.title}</span>
                {badge !== null && badge !== undefined && badge !== "" && (
                  <span className="shrink-0 text-[11px] font-normal tabular-nums text-muted-foreground">
                    {badge}
                  </span>
                )}
              </button>
            );
          })}
        </div>
      )}

      <div className="min-h-0 flex-1 overflow-y-auto px-3 pb-3">
        {sessions.length === 0 ? (
          <p className="px-2 py-4 text-center text-xs text-muted-foreground">
            no sessions yet
          </p>
        ) : (
          groups.map((group) => (
            <div key={group.label} className="flex flex-col">
              <div className="px-2 pb-1.5 pt-[18px] text-[13px] font-semibold text-foreground">
                {group.label}
              </div>
              {group.sessions.map((session) => (
                <SessionRow
                  key={session.path}
                  session={session}
                  selected={selectedPath === session.path}
                  recording={activePath === session.path}
                  busyWord={busyPaths?.[session.path]}
                  onSelect={onSelect}
                  onDelete={onDelete}
                  onOpenFile={onOpenFile}
                  onRevealInFinder={onRevealInFinder}
                  pluginActions={pluginActions}
                  onRunPluginAction={(pid, aid, p) => void runSessionAction(pid, aid, p)}
                />
              ))}
            </div>
          ))
        )}
      </div>
    </aside>
  );
});
