import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { FrontendShell } from "../components/FrontendShell";

afterEach(cleanup);

it("renders an unsupported Windows-capability fixture without native startup or fallback", () => {
  const native = vi.fn();
  render(
    <FrontendShell
      native={{
        kind: "unavailable",
        reason: "Native media is unsupported on Windows.",
      }}
      conversation={native}
    />,
  );
  for (let i = 0; i < 3; i++) {
    fireEvent.click(
      screen.getByRole("button", { name: "Native conversation" }),
    );
    expect(screen.getByRole("status").textContent).toContain(
      "unsupported on Windows",
    );
    fireEvent.click(screen.getByRole("button", { name: "DCS observation" }));
    expect(screen.getByRole("status").textContent).toContain(
      "unavailable in this host",
    );
  }
  expect(native).not.toHaveBeenCalled();
  expect(screen.queryByRole("button", { name: "Start" })).toBeNull();
});
