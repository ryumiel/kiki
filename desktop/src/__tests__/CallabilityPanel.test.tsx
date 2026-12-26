import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { dcsScenario } from "../../preview/dcs-scenarios";
import { CallabilityPanel } from "../components/views/CallabilityPanel";

afterEach(cleanup);

it("clears a vanished recipient class while retaining the command search", () => {
  const entries = dcsScenario("current").state?.capabilities;
  if (!entries) throw new Error("missing current capabilities");
  const { rerender } = render(<CallabilityPanel entries={entries} />);
  const selector = screen.getByLabelText(
    "Filter by recipient class",
  ) as HTMLSelectElement;
  const input = screen.getByLabelText("Search commands") as HTMLInputElement;
  fireEvent.change(selector, { target: { value: "ATC" } });
  fireEvent.change(input, { target: { value: "bogey" } });
  expect(screen.queryByText("AWACS.BOGEY_DOPE")).toBeNull();

  rerender(
    <CallabilityPanel
      entries={entries.filter((entry) => entry.recipient_class !== "ATC")}
    />,
  );
  expect(selector.value).toBe("");
  expect(input.value).toBe("bogey");
  expect(screen.getByText("AWACS.BOGEY_DOPE")).toBeTruthy();

  rerender(<CallabilityPanel entries={entries} />);
  expect(selector.value).toBe("");
  expect(screen.queryByText("ATC.REQUEST_TAKEOFF")).toBeNull();
  expect(screen.getByText("AWACS.BOGEY_DOPE")).toBeTruthy();
});
