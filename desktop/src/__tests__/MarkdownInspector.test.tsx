import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { MarkdownInspector } from "../components/MarkdownInspector";
import { markdownInspector } from "../core/deploymentApi";

vi.mock("../core/deploymentApi", () => ({ markdownInspector: vi.fn() }));
afterEach(() => {
  cleanup();
  vi.resetAllMocks();
});

it("hides an earlier private summary immediately on revoke and owner replacement", async () => {
  const snapshot = {
    alias: "local",
    path: "page.md",
    branch: "accepted",
    blob: "blob B",
    commit: "commit B",
    observed_at: "today",
    bytes: 9,
  };
  const view = {
    snapshot,
    revocation: null,
    revoking: false,
    result: {
      snapshot: { ...snapshot, blob: "blob A", commit: "commit A" },
      status: "completed" as const,
      dispatch: null,
      old_snapshot: true,
      text: "Private A",
    },
  };
  vi.mocked(markdownInspector)
    .mockResolvedValueOnce(view)
    .mockImplementationOnce(() => new Promise(() => {}));
  const ui = render(<MarkdownInspector key="a" epoch="a" conversationId="a" />);
  fireEvent.click(screen.getByText("Private Markdown summary"));
  await screen.findByText("Private A");
  expect(screen.getByText(/From an earlier snapshot/)).toBeTruthy();
  expect(screen.getByText("blob B")).toBeTruthy();
  fireEvent.click(screen.getByText("Revoke access"));
  expect(screen.queryByText("Private A")).toBeNull();
  ui.rerender(<MarkdownInspector key="b" epoch="b" conversationId="b" />);
  expect(screen.queryByText("blob B")).toBeNull();
  expect(screen.queryByText("Private A")).toBeNull();
});
