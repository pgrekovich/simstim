import {
  BarChart3,
  BookOpen,
  CheckCircle2,
  Clock,
  Database,
  FileText,
  Globe,
  Layers,
  ListChecks,
  MessageSquare,
  Mic,
  Puzzle,
  Radio,
  Send,
  Sparkles,
  Tag,
  Terminal,
  Users,
  Wand2,
  Webhook,
  type LucideIcon,
} from "lucide-react";

const ICON_MAP: Record<string, LucideIcon> = {
  puzzle: Puzzle,
  users: Users,
  radio: Radio,
  sparkles: Sparkles,
  "book-open": BookOpen,
  book: BookOpen,
  webhook: Webhook,
  send: Send,
  "list-checks": ListChecks,
  "file-text": FileText,
  tag: Tag,
  globe: Globe,
  terminal: Terminal,
  wand: Wand2,
  mic: Mic,
  clock: Clock,
  "chart-bar": BarChart3,
  layers: Layers,
  database: Database,
  "message-square": MessageSquare,
  "check-circle": CheckCircle2,
};

export function resolvePluginIcon(slug?: string | null): LucideIcon {
  if (!slug) return Puzzle;
  return ICON_MAP[slug.trim().toLowerCase()] ?? Puzzle;
}

export function PluginIcon({
  name,
  className,
}: {
  name?: string | null;
  className?: string;
}) {
  const Icon = resolvePluginIcon(name);
  return <Icon aria-hidden="true" className={className} />;
}
