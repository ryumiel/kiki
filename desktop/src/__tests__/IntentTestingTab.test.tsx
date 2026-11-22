import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { IntentTestingTab } from "../components/intents/IntentTestingTab";

// ── Mocks ─────────────────────────────────────────────────────────────────

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));

// Mock the API module used by IntentTestingTab
vi.mock("../core/testRecognitionApi", async () => {
  return {
    listRecipientClasses: vi.fn(),
    listIntentsForClass: vi.fn(),
    listWavFixtures: vi.fn(),
    startTestRecognition: vi.fn(),
    stopTestRecognition: vi.fn(),
    testRecognitionWithWav: vi.fn(),
  };
});

import { listen } from "@tauri-apps/api/event";
import type { RecipientClass } from "../core/testRecognitionApi";
import * as testRecognitionApi from "../core/testRecognitionApi";

const mockedApi = vi.mocked(testRecognitionApi);
const mockedListen = vi.mocked(listen);

// ── Helpers ───────────────────────────────────────────────────────────────

function recipientClasses(...classes: RecipientClass[]): RecipientClass[] {
  return classes;
}

function mockClasses(
  classes: RecipientClass[] = recipientClasses("ATC", "AWACS", "Carrier"),
) {
  mockedApi.listRecipientClasses.mockResolvedValue(classes);
  mockedApi.listIntentsForClass.mockResolvedValue([]);
  mockedApi.listWavFixtures.mockResolvedValue([]);
  // Ensure cleanup effect doesn't crash (stopTestRecognition is called on unmount)
  mockedApi.stopTestRecognition.mockResolvedValue({
    status: "no_match",
    intent_id: null,
    raw_transcript: null,
    recipient_class: "",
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

    expect(mockedApi.listRecipientClasses).toHaveBeenCalled();
  });

  it("recovers from an empty catalog without starting a recognition test", async () => {
    mockClasses(["ATC"]);
    mockedApi.listRecipientClasses.mockResolvedValueOnce([]);
    render(<IntentTestingTab />);
    const reload = await screen.findByRole("button", {
      name: "Reload catalog",
    });
    expect(
      screen.queryByText("Select a recipient class above to browse intents."),
    ).toBeNull();
    fireEvent.click(reload);
    await screen.findByRole("button", { name: "ATC" });
    expect(screen.getByText(/Live DCS commands use push-to-talk/)).toBeTruthy();
    expect(mockedApi.startTestRecognition).not.toHaveBeenCalled();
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

    mockedApi.listRecipientClasses.mockResolvedValue(
      recipientClasses("ATC", "AWACS"),
    );
    mockedApi.listIntentsForClass.mockResolvedValue(testIntents);
    mockedApi.listWavFixtures.mockResolvedValue([
      { name: "atc_request_takeoff_24k" },
    ]);

    render(<IntentTestingTab />);

    // Wait for class buttons to appear
    await waitFor(() => {
      expect(screen.getByText("ATC")).toBeDefined();
    });

    // Click the ATC button
    fireEvent.click(screen.getByText("ATC"));

    await waitFor(() => {
      expect(mockedApi.listIntentsForClass).toHaveBeenCalledWith("ATC");
      expect(mockedApi.listWavFixtures).toHaveBeenCalledWith("ATC");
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

    mockedApi.listRecipientClasses.mockResolvedValue(recipientClasses("ATC"));
    mockedApi.listIntentsForClass.mockResolvedValue(testIntents);
    mockedApi.listWavFixtures.mockResolvedValue([]);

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
    mockedApi.listRecipientClasses.mockResolvedValue(recipientClasses("ATC"));
    mockedApi.listIntentsForClass.mockResolvedValue([]);
    mockedApi.listWavFixtures.mockResolvedValue([]);
    mockedApi.startTestRecognition.mockResolvedValue(undefined);
    mockedApi.stopTestRecognition.mockResolvedValue({
      status: "no_match",
      intent_id: null,
      raw_transcript: null,
      recipient_class: "ATC",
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
      expect(mockedApi.startTestRecognition).toHaveBeenCalledWith("ATC");
    });

    // After starting, "Stop Test" button should appear
    await waitFor(() => {
      expect(screen.getByText("Stop Test")).toBeDefined();
    });

    // Click "Stop Test"
    fireEvent.click(screen.getByText("Stop Test"));

    await waitFor(() => {
      expect(mockedApi.stopTestRecognition).toHaveBeenCalled();
    });
  });

  it("renders WAV fixture buttons and invokes test_recognition_with_wav", async () => {
    mockedApi.listRecipientClasses.mockResolvedValue(recipientClasses("ATC"));
    mockedApi.listIntentsForClass.mockResolvedValue([]);
    mockedApi.listWavFixtures.mockResolvedValue([
      { name: "atc_request_takeoff_24k" },
      { name: "atc_inbound_for_landing_24k" },
    ]);
    mockedApi.testRecognitionWithWav.mockResolvedValue({
      status: "matched",
      intent_id: "COMMS.ATC_REQUEST_TAKEOFF",
      raw_transcript: "request takeoff",
      recipient_class: "ATC",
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
      expect(mockedApi.testRecognitionWithWav).toHaveBeenCalledWith(
        "ATC",
        "atc_request_takeoff_24k",
      );
    });

    // Result should appear in history with "WAV" badge
    await waitFor(() => {
      expect(screen.getByText("WAV")).toBeDefined();
      expect(screen.getByText("matched")).toBeDefined();
      expect(screen.getByText("COMMS.ATC_REQUEST_TAKEOFF")).toBeDefined();
    });
  });

  it("shows empty state when no WAV fixtures exist", async () => {
    mockedApi.listRecipientClasses.mockResolvedValue(recipientClasses("JTAC"));
    mockedApi.listIntentsForClass.mockResolvedValue([]);
    mockedApi.listWavFixtures.mockResolvedValue([]);

    render(<IntentTestingTab />);

    await waitFor(() => {
      expect(screen.getByText("JTAC")).toBeDefined();
    });

    fireEvent.click(screen.getByText("JTAC"));

    await waitFor(() => {
      expect(screen.getByText(/No WAV fixtures found for JTAC/)).toBeDefined();
    });
  });
});
