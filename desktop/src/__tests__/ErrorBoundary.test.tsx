import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ErrorBoundary } from "../components/ErrorBoundary";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn().mockResolvedValue(undefined),
}));

import { invoke } from "@tauri-apps/api/core";

function ThrowOnRender({ message }: { message: string }): never {
  throw new Error(message);
}

afterEach(() => {
  cleanup();
});

describe("ErrorBoundary (root)", () => {
  it("renders children when no error occurs", () => {
    render(
      <ErrorBoundary>
        <p>Hello</p>
      </ErrorBoundary>,
    );
    expect(screen.getByText("Hello")).toBeTruthy();
  });

  it("renders a full-screen fallback on render error", () => {
    vi.spyOn(console, "error").mockImplementation(() => {});

    render(
      <ErrorBoundary>
        <ThrowOnRender message="kaboom" />
      </ErrorBoundary>,
    );

    expect(
      screen.getByText("Kiki encountered an unexpected error"),
    ).toBeTruthy();
    expect(screen.getByText("kaboom")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Reload" })).toBeTruthy();

    expect(vi.mocked(invoke)).toHaveBeenCalledWith(
      "log_frontend_error",
      expect.objectContaining({ message: "kaboom", source: "root" }),
    );

    vi.mocked(console.error).mockRestore();
  });
});

describe("ErrorBoundary (view)", () => {
  it("renders an inline fallback with the view name", () => {
    vi.spyOn(console, "error").mockImplementation(() => {});

    render(
      <ErrorBoundary viewName="Dashboard">
        <ThrowOnRender message="view broke" />
      </ErrorBoundary>,
    );

    expect(screen.getByText("Something went wrong in Dashboard")).toBeTruthy();
    expect(screen.getByText("view broke")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Retry" })).toBeTruthy();

    expect(vi.mocked(invoke)).toHaveBeenCalledWith(
      "log_frontend_error",
      expect.objectContaining({
        message: "view broke",
        source: "Dashboard",
      }),
    );

    vi.mocked(console.error).mockRestore();
  });

  it("recovers when Retry is clicked and child no longer throws", () => {
    vi.spyOn(console, "error").mockImplementation(() => {});

    let shouldThrow = true;

    function MaybeBroken() {
      if (shouldThrow) {
        throw new Error("transient");
      }
      return <p>Recovered</p>;
    }

    render(
      <ErrorBoundary viewName="Test">
        <MaybeBroken />
      </ErrorBoundary>,
    );

    expect(screen.getByText("transient")).toBeTruthy();

    shouldThrow = false;
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));

    expect(screen.getByText("Recovered")).toBeTruthy();

    vi.mocked(console.error).mockRestore();
  });
});
