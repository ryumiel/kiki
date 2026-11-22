import {
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { Phrasebook } from "../components/views/Phrasebook";
import * as api from "../core/testRecognitionApi";

vi.mock("../core/testRecognitionApi", () => ({
  listRecipientClasses: vi.fn(async () => ["ATC", "Carrier"]),
  listIntentsForClass: vi.fn(async (recipient: string) => [
    {
      id: `${recipient}.LAND`,
      routing_category: recipient.toLowerCase(),
      description: "Landing clearance",
      parameter_grammar:
        recipient === "ATC" ? ["example value", "[unk]"] : null,
      phrases:
        recipient === "ATC"
          ? ["landing clearance", "request landing"]
          : ["check in"],
    },
  ]),
  listCapabilities: vi.fn(),
  startTestRecognition: vi.fn(),
}));

afterEach(cleanup);
it("finds alternate spoken phrases offline and retains the recipient when search clears", async () => {
  render(<Phrasebook />);
  await screen.findByText("2 matching commands");
  fireEvent.change(screen.getByRole("searchbox"), {
    target: { value: "REQUEST LANDING" },
  });
  expect(screen.getByText("1 matching command")).toBeDefined();
  expect(
    screen.getByText("request landing", { selector: "summary span" }),
  ).toBeDefined();
  fireEvent.change(screen.getByRole("combobox"), {
    target: { value: "Carrier" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Clear search" }));
  expect(
    screen.getByText("check in", { selector: "summary span" }),
  ).toBeDefined();
  expect(screen.getByText("1 matching command")).toBeDefined();
  expect(api.listCapabilities).not.toHaveBeenCalled();
  expect(api.startTestRecognition).not.toHaveBeenCalled();
});

it("matches primary or alternate frequencies before PTT and clears stale radio matches", async () => {
  vi.mocked(api.listCapabilities).mockResolvedValue([
    {
      id: "ATC.LAND",
      recipient_class: "ATC",
      kind: "comms",
      callable: false,
      blocked_reason: "RADIO_NOT_ACTIVE",
    },
    { id: "EXTRA", kind: "system", callable: true },
  ]);
  const comms = {
    player: { unit_id: 10, callsign: "Enfield11" },
    radios: [
      { name: "UHF", frequency_mhz: 123.45 },
      { name: "ICS", frequency_mhz: 123.5, intercom: true },
    ],
    recipients: {
      ATC: [
        { id_: 1, callsign: "Tower", freq: 125, altfreq: [123.4501] },
        { id_: 10, callsign: "Enfield 11", freq: 123.45 },
        { id_: 0, callsign: "Enfield 1-1", freq: 123.45 },
        { id_: 11, callsign: "Enfield12", freq: 123.45 },
      ],
      Carrier: [{ id_: 2, callsign: "Control", freq: 123.5 }],
    },
  };
  const page = render(<Phrasebook connected comms={comms} />);
  await screen.findByText("3 matching commands");
  const toggle = screen.getByRole("checkbox", { name: "On tuned radios" });
  fireEvent.click(toggle);
  await screen.findByText("1 matching command");
  expect(
    screen.getByRole("heading", { name: "UHF · 123.450 MHz" }),
  ).toBeDefined();
  for (const address of ["Tower, Enfield One One,", "tower enfield one one"]) {
    fireEvent.change(screen.getByRole("searchbox"), {
      target: { value: address + " request landing" },
    });
    expect(screen.getByText("1 matching command")).toBeDefined();
  }
  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "" } });
  const tower = screen.getByText("Tower", { selector: "summary" });
  expect(tower.parentElement?.hasAttribute("open")).toBe(false);
  fireEvent.click(tower);
  expect(tower.parentElement?.hasAttribute("open")).toBe(true);
  expect(screen.queryByText(/Enfield 11|Enfield 1-1/)).toBeNull();
  expect(screen.getByText("Enfield12", { selector: "summary" })).toBeDefined();
  fireEvent.change(screen.getByRole("combobox"), { target: { value: "ATC" } });
  fireEvent.change(screen.getByRole("searchbox"), {
    target: { value: "request landing" },
  });
  page.rerender(
    <Phrasebook
      connected
      comms={{ ...comms, radios: [{ name: "UHF", frequency_mhz: 125 }] }}
    />,
  );
  await screen.findByText("1 matching command");
  page.rerender(<Phrasebook connected comms={null} />);
  await screen.findByText(/Radio or recipient data unavailable/);
  fireEvent.click(toggle);
  await screen.findByText("1 matching command");
  expect((screen.getByRole("combobox") as HTMLSelectElement).value).toBe("ATC");
});

it("finds follow-up words offline and omits recognition tokens and execution status", async () => {
  render(<Phrasebook />);
  await screen.findByText("2 matching commands");
  fireEvent.change(screen.getByRole("searchbox"), {
    target: { value: "example value" },
  });
  await screen.findByText("1 matching command");
  expect(screen.getByText("Follow-up words")).toBeDefined();
  expect(screen.getByText("example value")).toBeDefined();
  expect(screen.queryByText("[unk]")).toBeNull();
  expect(
    screen.queryByText(/Execution blocked|Executable now|Availability unknown/),
  ).toBeNull();
});

it("filters each channel independently and restores browsing disclosures after search", async () => {
  vi.mocked(api.listCapabilities).mockResolvedValue([]);
  const comms = {
    player: { callsign: "Enfield11" },
    radios: [
      { name: "UHF", frequency_mhz: 120 },
      { name: "VHF", frequency_mhz: 125 },
    ],
    recipients: {
      ATC: [
        { id_: 1, callsign: "Khanskaya", freq: 120 },
        { id_: 2, callsign: "Batumi", freq: 125 },
      ],
    },
  };
  render(<Phrasebook connected comms={comms} />);
  await screen.findByText("2 matching commands");
  fireEvent.click(screen.getByRole("checkbox"));
  const group = (name: string) =>
    screen.getByText(name, { selector: "summary" });
  fireEvent.click(group("Batumi"));
  const search = screen.getByRole("searchbox");
  fireEvent.change(search, {
    target: { value: "Khanskaya, Enfield One One, request landing" },
  });
  expect(group("Khanskaya").parentElement?.hasAttribute("open")).toBe(true);
  expect(screen.queryByRole("heading", { name: /VHF/ })).toBeNull();
  fireEvent.change(search, { target: { value: "request landing" } });
  expect(group("Batumi").parentElement?.hasAttribute("open")).toBe(true);
  expect(group("Khanskaya").parentElement?.hasAttribute("open")).toBe(true);
  expect(screen.getByText("1 matching command")).toBeDefined();
  fireEvent.click(screen.getByRole("button", { name: "Clear search" }));
  expect(group("Batumi").parentElement?.hasAttribute("open")).toBe(true);
  expect(group("Khanskaya").parentElement?.hasAttribute("open")).toBe(false);
});

it("puts only one speakable example in the summary and keeps variants and follow-ups in details", async () => {
  render(<Phrasebook />);
  await screen.findByText("2 matching commands");
  const carrier = screen
    .getByText("check in", { selector: "summary span" })
    .closest("summary")!;
  expect(carrier.textContent?.trim()).toBe("check in");
  fireEvent.click(carrier);
  expect(
    within(carrier.parentElement!).getByText("Optional recipient"),
  ).toBeDefined();
  expect(carrier.parentElement?.textContent).toContain("Marshal, check in");
  const atc = screen
    .getByText("landing clearance", { selector: "summary span" })
    .closest("summary")!;
  expect(atc.textContent).toBe("Tower, Enfield One One, landing clearance");
  fireEvent.click(atc);
  const details = within(atc.parentElement!);
  expect(details.getByText("Other wording")).toBeDefined();
  expect(
    details.getByText("example value").closest(".phrasebook-followup"),
  ).toBeTruthy();
  expect(details.queryByText("[unk]")).toBeNull();
});
it("recovers from phrase, recipient, and radio-data misses without resetting unrelated filters", async () => {
  vi.mocked(api.listCapabilities).mockResolvedValue([]);
  const comms = {
    player: {},
    radios: [{ name: "UHF", frequency_mhz: 120 }],
    recipients: { ATC: [{ id_: 1, callsign: "Tower", freq: 120 }] },
  };
  const page = render(<Phrasebook connected comms={comms} />);
  await screen.findByText("2 matching commands");
  const toggle = screen.getByRole("checkbox") as HTMLInputElement;
  const query = screen.getByRole("searchbox") as HTMLInputElement;
  const recipient = screen.getByRole("combobox") as HTMLSelectElement;
  fireEvent.click(toggle);
  fireEvent.change(query, { target: { value: "absent phrase" } });
  expect(screen.getByText(/No matching phrase for/)).toBeDefined();
  fireEvent.change(recipient, { target: { value: "Carrier" } });
  expect(screen.getByText(/No matching recipient for Carrier/)).toBeDefined();
  fireEvent.click(
    screen.getByRole("button", { name: "Show all tuned recipients" }),
  );
  expect(query.value).toBe("absent phrase");
  expect(toggle.checked).toBe(true);
  fireEvent.click(screen.getByRole("button", { name: "Clear search" }));
  await screen.findByText("1 matching command");
  fireEvent.change(recipient, { target: { value: "ATC" } });
  fireEvent.change(query, { target: { value: "landing" } });
  page.rerender(<Phrasebook connected comms={{ ...comms, recipients: {} }} />);
  expect(screen.getByText(/No matching recipient for ATC/)).toBeDefined();
  page.rerender(<Phrasebook connected comms={{ ...comms, radios: [] }} />);
  expect(screen.getByText(/Radio or recipient data unavailable/)).toBeDefined();
  fireEvent.click(
    screen.getByRole("button", { name: "Browse offline catalog" }),
  );
  expect(query.value).toBe("landing");
  expect(recipient.value).toBe("ATC");
  expect(toggle.checked).toBe(false);
  await screen.findByText("1 matching command");
});

it("offers to reload an empty catalog before reporting radio or phrase misses", async () => {
  vi.mocked(api.listRecipientClasses).mockResolvedValueOnce([]);
  render(<Phrasebook />);
  fireEvent.click(screen.getByRole("checkbox"));
  await screen.findByText(/no recipient classes/);
  expect(screen.queryByText(/Radio or recipient data unavailable/)).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  await screen.findByText(/Radio or recipient data unavailable/);
});
