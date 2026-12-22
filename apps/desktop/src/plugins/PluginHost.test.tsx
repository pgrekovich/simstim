import { act, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { PluginFrame } from "@/plugins/PluginFrame";
import { PluginHostProvider, usePluginHost } from "@/plugins/PluginHost";
import * as pluginsIpc from "@/lib/pluginsIpc";

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: vi.fn().mockResolvedValue(undefined),
  revealItemInDir: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("@/lib/pluginsIpc", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/pluginsIpc")>();
  return {
    ...actual,
    pluginsList: vi.fn(),
    pluginCallsRead: vi.fn(),
    pluginCallsUpdate: vi.fn(),
  };
});

function SlotsInspector() {
  const { tabViews, drawerViews, sidebarViews, sessionActions, badges } = usePluginHost();
  return (
    <div>
      <span data-testid="counts">
        {tabViews.length}:{drawerViews.length}:{sidebarViews.length}:{sessionActions.length}
      </span>
      <span data-testid="badge">{badges["glossary:tab"] ?? ""}</span>
      {tabViews.map((v) => (
        <PluginFrame
          key={v.key}
          pluginId={v.pluginId}
          entry={v.entry}
          slot="session.tab"
          viewId={v.view.id}
          title={v.view.title}
        />
      ))}
    </div>
  );
}

describe("PluginHost", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(pluginsIpc.pluginsList).mockResolvedValue([
      {
        id: "glossary",
        dir_path: "/tmp/plugins/glossary",
        enabled: true,
        audio_granted: false,
        is_symlink: false,
        source: "local",
        readme: null,
        error: null,
        manifest: {
          schema_version: 1,
          id: "glossary",
          name: "Glossary",
          version: "0.1.0",
          description: "Replace terms",
          author: "Tester",
          entry: "index.html",
          permissions: ["calls:read", "calls:write"],
          hooks: [],
          views: [
            { id: "tab", slot: "session.tab", title: "Glossary" },
            { id: "drawer", slot: "session.drawer", title: "Live Glossary" },
            { id: "home", slot: "sidebar.view", title: "All Terms" },
          ],
          actions: [{ id: "apply", slot: "session.action", title: "Apply glossary" }],
          settings: [],
        },
      },
    ]);
  });

  it("exposes views and actions from enabled plugins and binds RPC to the iframe source window", async () => {
    vi.mocked(pluginsIpc.pluginCallsUpdate).mockResolvedValue({
      path: "/tmp/call.md",
      title: "Call",
      date: "2026-09-09T10:00:00+02:00",
      durationSecs: 60,
      people: [],
      frontmatter: {},
      notes: "",
      summary: "",
      summaryModel: null,
      transcript: "[00:00:01] Alex: fixed",
      hasAudio: false,
      isRecording: false,
    });

    render(
      <PluginHostProvider
        activeCallPath="/tmp/call.md"
        liveState={{
          recording: false,
          path: null,
          startedAtMs: null,
          lines: [],
          interimMe: "",
          interimThem: "",
          hearing: null,
        }}
        onOpenCall={vi.fn()}
        onSeekAudio={vi.fn()}
        onNotify={vi.fn()}
      >
        <SlotsInspector />
      </PluginHostProvider>,
    );

    await waitFor(() => {
      expect(screen.getByTestId("counts")).toHaveTextContent("1:1:1:1");
    });

    const iframe = screen.getByTestId("plugin-frame-glossary-tab") as HTMLIFrameElement;
    expect(iframe.getAttribute("sandbox")).toBe("allow-scripts");
    const srcUrl = new URL(iframe.src);
    const instanceId = srcUrl.searchParams.get("instance")!;
    expect(instanceId).toBeTruthy();

    // Unregistered window source cannot spoof the iframe's instanceId.
    act(() => {
      window.dispatchEvent(
        new MessageEvent("message", {
          source: window,
          data: {
            simstimPlugin: 1,
            instanceId,
            kind: "rpc",
            reqId: 1,
            method: "calls.update",
            params: { path: "/tmp/call.md", patch: { transcript: "spoofed" } },
          },
        }),
      );
    });
    expect(pluginsIpc.pluginCallsUpdate).not.toHaveBeenCalled();

    // Authentic message from iframe.contentWindow succeeds and updates badges/calls.
    act(() => {
      window.dispatchEvent(
        new MessageEvent("message", {
          source: iframe.contentWindow,
          data: {
            simstimPlugin: 1,
            instanceId,
            kind: "ready",
          },
        }),
      );
      window.dispatchEvent(
        new MessageEvent("message", {
          source: iframe.contentWindow,
          data: {
            simstimPlugin: 1,
            instanceId,
            kind: "rpc",
            reqId: 2,
            method: "ui.setBadge",
            params: { viewId: "tab", badge: 3 },
          },
        }),
      );
      window.dispatchEvent(
        new MessageEvent("message", {
          source: iframe.contentWindow,
          data: {
            simstimPlugin: 1,
            instanceId,
            kind: "rpc",
            reqId: 3,
            method: "calls.update",
            params: { path: "/tmp/call.md", patch: { transcript: "[00:00:01] Alex: fixed" } },
          },
        }),
      );
    });

    await waitFor(() => {
      expect(screen.getByTestId("badge")).toHaveTextContent("3");
      expect(pluginsIpc.pluginCallsUpdate).toHaveBeenCalledWith("glossary", "/tmp/call.md", {
        transcript: "[00:00:01] Alex: fixed",
      });
    });
  });
});
