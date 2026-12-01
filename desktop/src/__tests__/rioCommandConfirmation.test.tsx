import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import "@testing-library/jest-dom/vitest";
import type { ReactNode } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { RioCommandConfirmation } from "../components/settings/RioCommandConfirmation";

const request = vi.hoisted(() => vi.fn());
vi.mock("../core/deploymentApi", () => ({
  commandConfirmationDefault: request,
}));
vi.mock("@ionic/react", async () => ({
  ...(await import("./ionicMock")),
  IonToggle: ({
    children,
    checked,
    disabled,
    onIonChange,
  }: {
    children: ReactNode;
    checked: boolean;
    disabled: boolean;
    onIonChange: (event: { detail: { checked: boolean } }) => void;
  }) => (
    <label>
      <input
        type="checkbox"
        checked={checked}
        disabled={disabled}
        onChange={(event) =>
          onIonChange({ detail: { checked: event.target.checked } })
        }
      />
      {children}
    </label>
  ),
}));

afterEach(() => {
  cleanup();
  request.mockReset();
});

it("uses the confirmed false value and sends a typed change to the same connection", async () => {
  request
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce(false)
    .mockResolvedValueOnce(true);
  render(<RioCommandConfirmation epoch="native-8" />);
  const control = await screen.findByRole("checkbox");
  expect(control).not.toBeChecked();
  fireEvent.click(control);
  await waitFor(() => expect(control).toBeChecked());
  expect(request.mock.calls).toEqual([
    ["native-8", { action: "availability" }],
    ["native-8", { action: "get" }],
    ["native-8", { action: "set", value: true }],
  ]);
});

it("sends no settings request when the optional feature is unavailable", async () => {
  request.mockResolvedValueOnce(false);
  render(<RioCommandConfirmation epoch="native-9" />);
  await waitFor(() => expect(request).toHaveBeenCalledTimes(1));
  expect(screen.queryByRole("checkbox")).not.toBeInTheDocument();
});

it("requires a fresh read after an unconfirmed write", async () => {
  request
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce(true)
    .mockRejectedValueOnce(new Error("unconfirmed"))
    .mockResolvedValueOnce(false);
  render(<RioCommandConfirmation epoch="native-10" />);
  fireEvent.click(await screen.findByRole("checkbox"));
  await screen.findByRole("alert");
  expect(screen.queryByRole("checkbox")).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Read current value" }));
  expect(await screen.findByRole("checkbox")).not.toBeChecked();
  expect(request).toHaveBeenLastCalledWith("native-10", { action: "get" });
});
