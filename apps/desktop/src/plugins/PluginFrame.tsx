import { useEffect, useId, useMemo, useRef, useState } from "react";
import { cn } from "@/lib/utils";
import { usePluginHost, type PluginSlotKind } from "@/plugins/PluginHost";

interface PluginFrameProps {
  pluginId: string;
  entry: string;
  slot: PluginSlotKind;
  viewId: string | null;
  title: string;
  className?: string;
}

export function PluginFrame({
  pluginId,
  entry,
  slot,
  viewId,
  title,
  className,
}: PluginFrameProps) {
  const { registerFrame, resolvedTheme, reloadEpochs } = usePluginHost();
  const reactId = useId();
  const reloadEpoch = reloadEpochs[pluginId] ?? 0;
  const instanceId = useMemo(
    () => `${pluginId}:${slot}:${viewId ?? "bg"}:${reactId}:${reloadEpoch}`,
    [pluginId, slot, viewId, reactId, reloadEpoch],
  );
  // Only the first paint reads the theme from the URL; later changes arrive as
  // context events. Following them here would reload the plugin and drop its state.
  const [initialTheme] = useState(resolvedTheme);
  const iframeRef = useRef<HTMLIFrameElement | null>(null);

  useEffect(() => {
    const el = iframeRef.current;
    if (!el) return;
    return registerFrame({
      instanceId,
      pluginId,
      slot,
      viewId,
      getWindow: () => el.contentWindow,
    });
  }, [instanceId, pluginId, registerFrame, slot, viewId]);

  const cleanEntry = entry.replace(/^\/+/, "");
  const src = useMemo(() => {
    const query = new URLSearchParams({
      instance: instanceId,
      plugin: pluginId,
      slot,
      theme: initialTheme,
      r: String(reloadEpoch),
    });
    if (viewId) query.set("view", viewId);
    return `simstim-plugin://localhost/p/${encodeURIComponent(pluginId)}/${cleanEntry}?${query.toString()}`;
  }, [cleanEntry, instanceId, pluginId, reloadEpoch, initialTheme, slot, viewId]);

  return (
    <iframe
      key={instanceId}
      ref={iframeRef}
      sandbox="allow-scripts"
      src={src}
      title={title}
      data-testid={`plugin-frame-${pluginId}-${viewId ?? slot}`}
      className={cn("h-full min-h-0 w-full flex-1 border-0 bg-transparent", className)}
    />
  );
}
