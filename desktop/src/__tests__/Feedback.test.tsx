import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { Feedback } from "../components/Feedback";
import { FrontendShell } from "../components/FrontendShell";
import { MarkdownInspector } from "../components/MarkdownInspector";
import { markdownInspector } from "../core/deploymentApi";
import { beginFeedback, listFeedback, saveFeedback } from "../core/feedback";

vi.mock("../core/feedback", () => ({
  beginFeedback: vi.fn(),
  listFeedback: vi.fn(),
  saveFeedback: vi.fn(),
}));
vi.mock("../core/deploymentApi", () => ({ markdownInspector: vi.fn() }));
afterEach(() => {
  cleanup();
  vi.resetAllMocks();
});

it.each([
  "Frontend",
  "Integration",
])("keeps the %s offline draft and native ID through a lost reply", async (role) => {
  const receipt = {
    record_id: "native-id",
    path: "local/native-id.md",
    sha256: "abc",
    bytes: 88,
  };
  vi.mocked(listFeedback)
    .mockResolvedValueOnce([])
    .mockResolvedValue([receipt]);
  vi.mocked(beginFeedback).mockResolvedValue(receipt.record_id);
  vi.mocked(saveFeedback)
    .mockRejectedValueOnce(new Error("Lost reply"))
    .mockResolvedValue(receipt);
  const open = () => {
    const ui = render(
      <FrontendShell
        native={{ kind: "unavailable", reason: "offline" }}
        conversation={() => null}
        runtimeTools={role === "Integration" ? () => null : undefined}
        feedback={<Feedback />}
      />,
    );
    fireEvent.click(
      screen.getByText("Report a problem", { selector: "button" }),
    );
    return ui;
  };
  const ui = open();
  fireEvent.change(screen.getByLabelText("Title"), {
    target: { value: "Title A" },
  });
  fireEvent.change(screen.getByLabelText("What happened?"), {
    target: { value: "Details" },
  });
  await screen.findByRole("button", { name: "Save locally" });
  fireEvent.click(screen.getByText("Save locally"));
  expect((await screen.findByRole("alert")).textContent).toContain(
    "Lost reply",
  );
  expect(screen.queryByText(/Saved locally/)).toBeNull();
  fireEvent.click(screen.getByText("DCS observation"));
  fireEvent.click(screen.getByText("Report a problem", { selector: "button" }));
  expect(screen.getByDisplayValue("Details")).toBeTruthy();
  fireEvent.click(screen.getByText("Retry local save"));
  await screen.findByText(/Saved locally/);
  expect(beginFeedback).toHaveBeenCalledTimes(1);
  expect(vi.mocked(saveFeedback).mock.calls[1]).toEqual(
    vi.mocked(saveFeedback).mock.calls[0],
  );
  ui.unmount();
  open();
  const handoff =
    await screen.findByLabelText<HTMLTextAreaElement>("External handoff");
  expect(handoff.value).toContain(receipt.path);
  expect(handoff.value).toContain(receipt.sha256);
  expect(markdownInspector).not.toHaveBeenCalled();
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
