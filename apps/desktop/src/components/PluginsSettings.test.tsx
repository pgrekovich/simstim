import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { PluginsSettings } from "@/components/PluginsSettings";
import * as pluginsIpc from "@/lib/pluginsIpc";

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn().mockResolvedValue(null),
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
    pluginsBrowseCatalog: vi.fn(),
    pluginsSetEnabled: vi.fn().mockResolvedValue(undefined),
    pluginsSetAudioGrant: vi.fn().mockResolvedValue(undefined),
    pluginsInstallCatalog: vi.fn(),
    pluginsUninstall: vi.fn().mockResolvedValue(undefined),
    pluginsGetSettings: vi.fn().mockResolvedValue({ values: {}, configured_secrets: {} }),
    pluginsSaveSettings: vi.fn().mockResolvedValue({ values: {}, configured_secrets: {} }),
  };
});

describe("PluginsSettings", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(pluginsIpc.pluginsList).mockResolvedValue([
      {
        id: "diarizer",
        dir_path: "/tmp/plugins/diarizer",
        enabled: false,
        audio_granted: false,
        is_symlink: false,
        source: "local",
        readme: null,
        error: null,
        manifest: {
          schema_version: 1,
          id: "diarizer",
          name: "Remote Diarizer",
          version: "0.1.0",
          description: "Identify remote speakers from stereo call audio.",
          author: "Tester",
          entry: "index.html",
          permissions: ["calls:read", "calls:write", "audio:read", "network:api.example.com"],
          hooks: ["on_transcript_ready"],
          views: [],
          actions: [],
          settings: [],
        },
      },
    ]);
    vi.mocked(pluginsIpc.pluginsBrowseCatalog).mockResolvedValue([
      {
        id: "transcript-glossary",
        name: "Transcript Glossary",
        version: "0.1.0",
        description: "Fix terms after calls.",
        author: "Simstim",
        permissions: ["calls:read", "calls:write"],
        hooks: ["on_transcript_ready"],
        views: [],
        actions: [],
        files: [],
        compatible: true,
      },
    ]);
  });

  it("does not fetch the GitHub catalog until the Browse tab is selected", async () => {
    render(<PluginsSettings open />);

    await screen.findByText("Remote Diarizer");
    expect(pluginsIpc.pluginsBrowseCatalog).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("tab", { name: "Browse" }));
    await screen.findByText("Transcript Glossary");
    expect(pluginsIpc.pluginsBrowseCatalog).toHaveBeenCalledTimes(1);
  });

  it("requires explicit audio confirmation and warns when combined with network permissions", async () => {
    render(<PluginsSettings open />);

    await screen.findByText("Remote Diarizer");
    fireEvent.click(screen.getByRole("checkbox", { name: "Enable Remote Diarizer" }));

    // Confirmation dialog appears before enabling, warning about external network upload.
    await screen.findByText(/Allow Remote Diarizer to read call audio\?/i);
    expect(screen.getByRole("alert")).toHaveTextContent(/api\.example\.com/);
    expect(pluginsIpc.pluginsSetEnabled).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Allow audio access" }));
    await waitFor(() => {
      expect(pluginsIpc.pluginsSetEnabled).toHaveBeenCalledWith("diarizer", true, true);
    });
  });
});
