// @vitest-environment node

import { expect, it } from "vitest";
import { addressForm } from "../components/views/phrasebookAddress";

it("uses the full ATC form for taxi and callsign addressing on shared frequencies", () => {
  const format = (count: number) =>
    addressForm(
      "ATC",
      "taxi for departure",
      { name: "Khanskaya", count },
      "Enfield11",
    );
  expect(format(1).prefix).toBe("Ground, Enfield One One,");
  expect(format(2).prefix).toBe("Khanskaya, Enfield One One,");
});
it("marks optional addresses only on unambiguous channels and respects crew sender rules", () => {
  expect(
    addressForm("Carrier", "check in", { name: "Stennis", count: 1 }).prefix,
  ).toBe("[Stennis]");
  expect(
    addressForm("Carrier", "check in", { name: "Stennis", count: 2 }).prefix,
  ).toBe("Stennis");
  expect(addressForm("GroundCrew", "request repair")).toEqual({
    prefix: "Chief",
    alternate: "Sarge",
  });
  expect(addressForm("Jester", "example").alternate).toBeUndefined();
});

it("shows Approach for inbound to a sole ATC contact", () => {
  for (const body of ["inbound", "inbound for landing"]) {
    expect(
      addressForm("ATC", body, { name: "Khanskaya", count: 1 }, "Enfield11"),
    ).toEqual({
      prefix: "Approach, Enfield One One,",
      alternate: "Khanskaya, Enfield One One,",
    });
  }
});

it("uses both intercom recipients and suppresses live sender forms without a callsign", () => {
  expect(addressForm("Jester", "example").prefix).toBe("Jester");
  const contact = { name: "Khanskaya", count: 1 };
  expect(addressForm("ATC", "inbound", contact)).toEqual({
    prefix: "",
    missingSender: true,
  });
  for (const recipient of ["Carrier", "AWACS", "Flight", "JTAC", "Tanker"]) {
    expect(
      addressForm(recipient, "example", { name: "Test", count: 1 }),
    ).toEqual({ prefix: "[Test]", alternate: undefined });
    expect(
      addressForm(
        recipient,
        "example",
        { name: "Test", count: 2 },
        "Enfield11",
      ),
    ).toEqual({ prefix: "Test", alternate: "Test, Enfield One One," });
  }
});

it("normalizes live compound callsigns and numeric suffixes like the Rust grammar", () => {
  expect(
    addressForm(
      "ATC",
      "inbound",
      { name: "Mineralnye-Vody", count: 2 },
      "Blue-Fox1-1",
    ).prefix,
  ).toBe("Mineralnye Vody, Blue Fox One One,");
  expect(
    addressForm(
      "Carrier",
      "check in",
      { name: "Rough.Rider", count: 2 },
      "Blue2A1",
    ).alternate,
  ).toBe("Rough Rider, Blue Two One,");
});
it("omits forms that require a live sender or recipient missing from the grammar", () => {
  expect(
    addressForm("ATC", "inbound", { name: "Tower", count: 1 }, "11"),
  ).toEqual({ prefix: "", missingSender: true });
  expect(
    addressForm("ATC", "inbound", { name: "23", count: 2 }, "Enfield11"),
  ).toEqual({ prefix: "", missingRecipient: true });
  expect(
    addressForm("ATC", "inbound", { name: "23", count: 1 }, "Enfield11").prefix,
  ).toBe("Approach, Enfield One One,");
  expect(
    addressForm("Carrier", "check in", { name: "---", count: 2 }, "Enfield11"),
  ).toEqual({ prefix: "", missingRecipient: true });
  expect(
    addressForm("Carrier", "check in", { name: "---", count: 1 }, "Enfield11"),
  ).toEqual({ prefix: "" });
  expect(
    addressForm("Carrier", "check in", { name: "Stennis", count: 1 }, "11")
      .alternate,
  ).toBeUndefined();
});
