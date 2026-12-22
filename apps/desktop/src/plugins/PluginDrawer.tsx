import { X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { PluginFrame } from "@/plugins/PluginFrame";
import { PluginIcon } from "@/plugins/pluginIcons";
import type { ResolvedPluginView } from "@/plugins/PluginHost";

interface PluginDrawerProps {
  width?: number;
  item: ResolvedPluginView;
  onClose: () => void;
}

export function PluginDrawer({ width = 300, item, onClose }: PluginDrawerProps) {
  return (
    <aside
      aria-label={item.view.title}
      style={{ width }}
      className="flex h-full shrink-0 flex-col border-l border-foreground/[0.12] bg-sidebar"
    >
      <div className="flex h-14 shrink-0 items-center justify-between border-b border-foreground/[0.09] pl-[18px] pr-3">
        <div className="flex min-w-0 items-center gap-2">
          <PluginIcon name={item.view.icon} className="size-[14px] shrink-0 text-quiet-foreground" />
          <h2 className="truncate text-[12.5px] font-semibold">{item.view.title}</h2>
        </div>
        <Button
          variant="ghost"
          size="icon"
          className="size-6 rounded-md text-muted-foreground"
          aria-label="Close"
          title="Close"
          onClick={onClose}
        >
          <X className="size-[14px]" />
        </Button>
      </div>
      <div className="flex min-h-0 flex-1 flex-col">
        <PluginFrame
          pluginId={item.pluginId}
          entry={item.entry}
          slot="session.drawer"
          viewId={item.view.id}
          title={item.view.title}
        />
      </div>
    </aside>
  );
}
