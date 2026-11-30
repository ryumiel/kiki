import "@testing-library/jest-dom/vitest";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { HostRioPairing } from "../components/settings/HostRioPairing";
import { invokeCommand } from "../core/invoke";

vi.mock("../core/invoke", () => ({ invokeCommand: vi.fn() }));
const invoke = vi.mocked(invokeCommand);

beforeEach(() => invoke.mockReset());
afterEach(cleanup);

it("revokes only the selected installation on the instance from the displayed list", async () => {
  invoke
    .mockResolvedValueOnce({
      instance: "observed-instance",
      installations: [
        { id: "first-id", device: "Fixture", app: "Kiki Frontend" },
        { id: "second-id", device: "Fixture", app: "Kiki Frontend" },
      ],
    })
    .mockResolvedValueOnce(undefined);
  render(<HostRioPairing active />);
  fireEvent.click(
    screen.getByRole("button", { name: "List paired installations" }),
  );
  await screen.findByText("second-id");
  fireEvent.click(screen.getAllByRole("button", { name: "Revoke" })[1]);
  expect(
    screen.getByRole("group", { name: "Confirm revocation" }),
  ).toHaveTextContent("second-id");
  fireEvent.click(screen.getByRole("button", { name: "Confirm revoke" }));
  await waitFor(() =>
    expect(invoke).toHaveBeenLastCalledWith("host_rio_pair_revoke", {
      instance: "observed-instance",
      id: "second-id",
    }),
  );
});

it("clears displayed enrollment material when leaving host pairing controls", async () => {
  invoke.mockResolvedValueOnce({
    address: "192.0.2.1:9000",
    code: "fixture-code",
  });
  const { rerender } = render(<HostRioPairing active />);
  fireEvent.click(screen.getByRole("button", { name: "Add client" }));
  await screen.findByText("fixture-code");
  rerender(<HostRioPairing active={false} />);
  rerender(<HostRioPairing active />);
  expect(screen.queryByText("fixture-code")).not.toBeInTheDocument();
});
