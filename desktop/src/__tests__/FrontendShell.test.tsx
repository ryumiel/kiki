import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { FrontendShell } from "../components/FrontendShell";
import { Sidebar, type ViewTab } from "../components/layout/Sidebar";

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

it("routes runtime shortcuts only while the actual runtime surface is visible", () => {
  function Runtime({ visible }: { visible: boolean }) {
    const [tab, setTab] = useState<ViewTab>("dashboard");
    return (
      <Sidebar activeTab={tab} setActiveTab={setTab} surfaceVisible={visible} />
    );
  }
  render(
    <FrontendShell
      native={{ kind: "unavailable", reason: "Unavailable" }}
      conversation={() => null}
      observation={<p>Observation</p>}
      runtimeTools={(visible) => <Runtime visible={visible} />}
    />,
  );
  expect(
    screen.getByRole("button", { name: "Dashboard", current: "page" }),
  ).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "DCS observation" }));
  const hiddenShortcut = new KeyboardEvent("keydown", {
    key: "t",
    ctrlKey: true,
    bubbles: true,
    cancelable: true,
  });
  document.dispatchEvent(hiddenShortcut);
  expect(hiddenShortcut.defaultPrevented).toBe(false);
  fireEvent.click(screen.getByRole("button", { name: "Runtime tools" }));
  expect(
    screen.getByRole("button", { name: "Dashboard", current: "page" }),
  ).toBeTruthy();
  fireEvent.keyDown(document, { key: "t", ctrlKey: true });
  expect(
    screen.getByRole("button", { name: "Session Timeline", current: "page" }),
  ).toBeTruthy();
});
