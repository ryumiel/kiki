import "@testing-library/jest-dom/vitest";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QRCodeSVG } from "qrcode.react";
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
    code: "2345-ABCD",
  });
  const { rerender } = render(<HostRioPairing active />);
  fireEvent.click(screen.getByRole("button", { name: "Add client" }));
  await screen.findByText("2345-ABCD");
  expect(
    screen.getByRole("img", { name: "Rio invitation QR code" }),
  ).toBeInTheDocument();
  rerender(<HostRioPairing active={false} />);
  rerender(<HostRioPairing active />);
  expect(screen.queryByText("2345-ABCD")).not.toBeInTheDocument();
  expect(
    screen.queryByRole("img", { name: "Rio invitation QR code" }),
  ).not.toBeInTheDocument();
});

it("encodes only the displayed code and hides the QR with the invitation", async () => {
  const code = "2345-ABCD";
  const reference = render(
    <QRCodeSVG value={code} size={174} marginSize={4} level="M" />,
  );
  const paths = (root: ParentNode) =>
    Array.from(root.querySelectorAll("path"), (path) => path.getAttribute("d"));
  const expected = paths(reference.container);
  expect(expected.length).toBeGreaterThan(0);
  reference.unmount();

  invoke.mockResolvedValueOnce({ address: "192.0.2.1:9000", code });
  render(<HostRioPairing active />);
  fireEvent.click(screen.getByRole("button", { name: "Add client" }));
  const qr = await screen.findByRole("img", { name: "Rio invitation QR code" });
  expect(paths(qr)).toEqual(expected);
  fireEvent.click(screen.getByRole("button", { name: "Hide code" }));
  expect(qr).not.toBeInTheDocument();
  expect(screen.queryByText(code)).not.toBeInTheDocument();
});
