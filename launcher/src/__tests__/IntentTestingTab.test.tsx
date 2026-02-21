import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor, cleanup } from "@testing-library/react";
import { IntentTestingTab } from "../components/intents/IntentTestingTab";

// ── Mocks ─────────────────────────────────────────────────────────────────

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

const mockedInvoke = vi.mocked(invoke);
const mockedListen = vi.mocked(listen);

// ── Helpers ───────────────────────────────────────────────────────────────

function mockClasses(classes: string[] = ["ATC", "AWACS", "Carrier"]) {
  mockedInvoke.mockImplementation(async (cmd: string) => {
    if (cmd === "list_recipient_classes") return classes;
    if (cmd === "list_intents_for_class") return [];
    if (cmd === "list_wav_fixtures") return [];
    return null;
  });
}

// ── Tests ─────────────────────────────────────────────────────────────────

describe("IntentTestingTab", () => {
  beforeEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it("renders class selector buttons", async () => {
    mockClasses(["ATC", "AWACS", "Carrier"]);

    render(<IntentTestingTab />);

    await waitFor(() => {
      expect(screen.getByText("ATC")).toBeDefined();
      expect(screen.getByText("AWACS")).toBeDefined();
      expect(screen.getByText("Carrier")).toBeDefined();
    });

    expect(mockedInvoke).toHaveBeenCalledWith("list_recipient_classes");
  });

  it("fetches intents and WAV fixtures on class selection", async () => {
    const testIntents = [
      {
        id: "COMMS.ATC_INBOUND",
        description: "Inbound",
        phrases: ["inbound"],
        category: "atc",
        vaicom_slug: null,
        triggers: null,
        cooldown_seconds: null,
        recipient_type: null,
        parameter_grammar: null,
      },
    ];

    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "list_recipient_classes") return ["ATC", "AWACS"];
      if (cmd === "list_intents_for_class") return testIntents;
      if (cmd === "list_wav_fixtures") return [{ name: "atc_request_takeoff_24k" }];
      return null;
    });

    render(<IntentTestingTab />);

    // Wait for class buttons to appear
    await waitFor(() => {
      expect(screen.getByText("ATC")).toBeDefined();
    });

    // Click the ATC button
    fireEvent.click(screen.getByText("ATC"));

    await waitFor(() => {
      expect(mockedInvoke).toHaveBeenCalledWith("list_intents_for_class", {
        class: "ATC",
      });
      expect(mockedInvoke).toHaveBeenCalledWith("list_wav_fixtures", {
        class: "ATC",
      });
    });
  });

  it("renders intent list with phrases", async () => {
    const testIntents = [
      {
        id: "COMMS.ATC_INBOUND",
        description: "Inbound to airfield",
        phrases: ["inbound", "inbound for landing"],
        category: "atc",
        vaicom_slug: null,
        triggers: null,
        cooldown_seconds: null,
        recipient_type: null,
        parameter_grammar: null,
      },
      {
        id: "COMMS.ATC_REQUEST_TAKEOFF",
        description: "Request takeoff",
        phrases: ["request takeoff"],
        category: "atc",
        vaicom_slug: null,
        triggers: null,
        cooldown_seconds: null,
        recipient_type: null,
        parameter_grammar: null,
      },
    ];

    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "list_recipient_classes") return ["ATC"];
      if (cmd === "list_intents_for_class") return testIntents;
      if (cmd === "list_wav_fixtures") return [];
      return null;
    });

    render(<IntentTestingTab />);

    await waitFor(() => {
      expect(screen.getByText("ATC")).toBeDefined();
    });

    fireEvent.click(screen.getByText("ATC"));

    await waitFor(() => {
      expect(screen.getByText("COMMS.ATC_INBOUND")).toBeDefined();
      expect(screen.getByText("COMMS.ATC_REQUEST_TAKEOFF")).toBeDefined();
      expect(screen.getByText("Inbound to airfield")).toBeDefined();
      expect(screen.getByText("Request takeoff")).toBeDefined();
    });

    // Click to expand and see phrases
    fireEvent.click(screen.getByText("COMMS.ATC_INBOUND"));

    await waitFor(() => {
      expect(screen.getByText("inbound")).toBeDefined();
      expect(screen.getByText("inbound for landing")).toBeDefined();
    });
  });

  it("toggle button starts and stops test", async () => {
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "list_recipient_classes") return ["ATC"];
      if (cmd === "list_intents_for_class") return [];
      if (cmd === "list_wav_fixtures") return [];
      if (cmd === "start_test_recognition") return null;
      if (cmd === "stop_test_recognition")
        return {
          status: "no_match",
          intent_id: null,
          raw_transcript: null,
          recipient_class: "ATC",
        };
      return null;
    });
    mockedListen.mockResolvedValue(() => {});

    render(<IntentTestingTab />);

    await waitFor(() => {
      expect(screen.getByText("ATC")).toBeDefined();
    });

    // Select a class first (required to enable Start Test)
    fireEvent.click(screen.getByText("ATC"));

    await waitFor(() => {
      expect(screen.getByText("Start Test")).toBeDefined();
    });

    // Click "Start Test"
    fireEvent.click(screen.getByText("Start Test"));

    await waitFor(() => {
      expect(mockedInvoke).toHaveBeenCalledWith("start_test_recognition", {
        class: "ATC",
      });
    });

    // After starting, "Stop Test" button should appear
    await waitFor(() => {
      expect(screen.getByText("Stop Test")).toBeDefined();
    });

    // Click "Stop Test"
    fireEvent.click(screen.getByText("Stop Test"));

    await waitFor(() => {
      expect(mockedInvoke).toHaveBeenCalledWith("stop_test_recognition");
    });
  });

  it("renders WAV fixture buttons and invokes test_recognition_with_wav", async () => {
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "list_recipient_classes") return ["ATC"];
      if (cmd === "list_intents_for_class") return [];
      if (cmd === "list_wav_fixtures")
        return [
          { name: "atc_request_takeoff_24k" },
          { name: "atc_inbound_for_landing_24k" },
        ];
      if (cmd === "test_recognition_with_wav")
        return {
          status: "matched",
          intent_id: "COMMS.ATC_REQUEST_TAKEOFF",
          raw_transcript: "request takeoff",
          recipient_class: "ATC",
        };
      return null;
    });

    render(<IntentTestingTab />);

    await waitFor(() => {
      expect(screen.getByText("ATC")).toBeDefined();
    });

    fireEvent.click(screen.getByText("ATC"));

    // WAV fixture buttons should appear
    await waitFor(() => {
      expect(screen.getByText("request takeoff")).toBeDefined();
      expect(screen.getByText("inbound for landing")).toBeDefined();
    });

    // Click a WAV fixture button
    fireEvent.click(screen.getByText("request takeoff"));

    await waitFor(() => {
      expect(mockedInvoke).toHaveBeenCalledWith("test_recognition_with_wav", {
        class: "ATC",
        fixtureName: "atc_request_takeoff_24k",
      });
    });

    // Result should appear in history with "WAV" badge
    await waitFor(() => {
      expect(screen.getByText("WAV")).toBeDefined();
      expect(screen.getByText("matched")).toBeDefined();
      expect(screen.getByText("COMMS.ATC_REQUEST_TAKEOFF")).toBeDefined();
    });
  });

  it("shows empty state when no WAV fixtures exist", async () => {
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "list_recipient_classes") return ["JTAC"];
      if (cmd === "list_intents_for_class") return [];
      if (cmd === "list_wav_fixtures") return [];
      return null;
    });

    render(<IntentTestingTab />);

    await waitFor(() => {
      expect(screen.getByText("JTAC")).toBeDefined();
    });

    fireEvent.click(screen.getByText("JTAC"));

    await waitFor(() => {
      expect(
        screen.getByText(/No WAV fixtures found for JTAC/),
      ).toBeDefined();
    });
  });
});
