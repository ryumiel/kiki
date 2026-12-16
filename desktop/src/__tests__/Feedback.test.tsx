import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { Feedback } from "../components/Feedback";
import { FrontendShell } from "../components/FrontendShell";
import { MarkdownInspector } from "../components/MarkdownInspector";
import type { FeedbackReply } from "../contracts/FeedbackReply";
import { markdownInspector } from "../core/deploymentApi";
import { rioFeedback } from "../core/feedback";

vi.mock("../core/feedback", () => ({ rioFeedback: vi.fn() }));
vi.mock("../core/deploymentApi", () => ({ markdownInspector: vi.fn() }));
afterEach(() => {
  cleanup();
  vi.resetAllMocks();
  vi.unstubAllGlobals();
});
const ready: FeedbackReply = {
  connection: "epoch-A",
  host: "Rio A",
  conversation: "chat-A",
  result: "ready",
  reason: null,
  record_id: null,
  markdown: null,
  sha256: null,
  items: [],
  next_cursor: null,
  sync_status: null,
  uncertain: false,
  form_available: true,
  status_check: false,
  voice: null,
  voice_record: null,
  voice_check: false,
};
const api = vi.mocked(rioFeedback);
function open(role: string) {
  render(
    <FrontendShell
      native={{ kind: "unavailable", reason: "offline" }}
      conversation={() => null}
      runtimeTools={role === "Integration" ? () => null : undefined}
      feedback={<Feedback />}
    />,
  );
  fireEvent.click(screen.getByText("Report a problem", { selector: "button" }));
}
it.each([
  "Frontend",
  "Integration",
])("submits a form and copies exact inert Markdown in %s", async (role) => {
  const markdown = "# Title\n\n<script>test</script>  \n";
  const writeText = vi.fn().mockResolvedValue(undefined);
  vi.stubGlobal("navigator", { clipboard: { writeText } });
  api.mockImplementation(async (action) => {
    if (action === "Inspect") return ready;
    if (typeof action === "object" && "Submit" in action)
      return { ...ready, result: "saved", record_id: "id" };
    if (typeof action === "object" && "List" in action)
      return {
        ...ready,
        result: "ok",
        items: [{ title: "Title A", created_at: "today", record_id: "id" }],
      };
    return {
      ...ready,
      result: "ok",
      markdown,
      record_id: "id",
      sha256: "digest",
    };
  });
  open(role);
  fireEvent.change(await screen.findByLabelText("Title"), {
    target: { value: "Title A" },
  });
  fireEvent.change(screen.getByLabelText("What happened?"), {
    target: { value: "Details" },
  });
  fireEvent.click(screen.getByText("Submit to Rio"));
  await screen.findByText(/Saved on Rio/);
  expect(api).toHaveBeenCalledWith(
    {
      Submit: {
        title: "Title A",
        observation: "Details",
        expected: null,
        steps: null,
        corrects: null,
      },
    },
    "epoch-A",
  );
  fireEvent.click(screen.getByText("Browse reports"));
  fireEvent.click(await screen.findByText(/Title A · today/));
  await screen.findByText("digest");
  expect(document.querySelector("pre")?.textContent).toBe(markdown);
  expect(writeText).not.toHaveBeenCalled();
  fireEvent.click(screen.getByText("Copy original Markdown"));
  await screen.findByText("Original Markdown copied.");
  expect(writeText).toHaveBeenCalledWith(markdown);
  expect(markdownInspector).not.toHaveBeenCalled();
});
it.each([
  "offline",
  "revoked",
  "unsupported",
])("prevents authoring when %s", async (result) => {
  api.mockResolvedValue({ ...ready, result });
  open("Integration");
  const explanation = {
    offline: /connect to a paired Rio/i,
    revoked: /rejected this pairing/i,
    unsupported: /does not support shared Feedback/i,
  };
  await screen.findByText(explanation[result as keyof typeof explanation]);
  expect(screen.queryByText("Submit to Rio")).toBeNull();
  expect(api.mock.calls.every(([op]) => op === "Inspect")).toBe(true);
});
it("checks an uncertain operation without replaying its contents", async () => {
  api
    .mockResolvedValueOnce({ ...ready, uncertain: true, form_available: false })
    .mockResolvedValue({ ...ready, result: "saved", record_id: "original" });
  open("Frontend");
  fireEvent.click(await screen.findByText("Check submission status"));
  await screen.findByText(/Saved on Rio · original/);
  expect(api).toHaveBeenLastCalledWith("Status", "epoch-A");
});
it("keeps a new draft while checking an earlier Primary receipt", async () => {
  api.mockImplementation(async (action) =>
    action === "Inspect"
      ? { ...ready, status_check: true }
      : { ...ready, result: "committed_local" },
  );
  open("Frontend");
  fireEvent.change(await screen.findByLabelText("Message"), {
    target: { value: "New unsent observation" },
  });
  fireEvent.click(screen.getByText("Check submission status"));
  await screen.findByText("Saved locally in Primary.");
  expect(screen.getByDisplayValue("New unsent observation")).toBeTruthy();
});

it("reopens a separate form while preserving the checked text request", async () => {
  const checked = { ...ready, uncertain: true, form_available: true };
  api.mockImplementation(async (action) => {
    if (action === "Inspect") return checked;
    if (action === "Status") return { ...ready, result: "committed_local" };
    return { ...checked, result: "saved", record_id: "separate" };
  });
  open("Frontend");
  const title = await screen.findByLabelText("Title");
  expect(title.matches(":disabled")).toBe(false);
  expect(screen.getByLabelText("Message").matches(":disabled")).toBe(true);
  fireEvent.change(title, { target: { value: "Other" } });
  fireEvent.change(screen.getByLabelText("What happened?"), {
    target: { value: "A different issue" },
  });
  fireEvent.click(screen.getByText("Submit to Rio"));
  await screen.findByText(/Saved on Rio · separate/);
  fireEvent.click(screen.getByText("Check submission status"));
  await screen.findByText("Saved locally in Primary.");
  expect(api.mock.calls.filter(([a]) => typeof a === "object")).toHaveLength(1);
});

it("keeps an ambiguous form locked until status confirms its original", async () => {
  api.mockImplementation(async (action) => {
    if (action === "Inspect") return ready;
    if (action === "Status")
      return { ...ready, result: "saved", record_id: "first" };
    return {
      ...ready,
      result: "error",
      reason: "unavailable",
      uncertain: true,
      form_available: false,
    };
  });
  open("Integration");
  fireEvent.change(await screen.findByLabelText("Title"), {
    target: { value: "Panel" },
  });
  fireEvent.change(screen.getByLabelText("What happened?"), {
    target: { value: "Blank" },
  });
  fireEvent.click(screen.getByText("Submit to Rio"));
  await screen.findByRole("alert");
  expect(screen.getByText("Submit to Rio").matches(":disabled")).toBe(true);
  fireEvent.click(screen.getByText("Check submission status"));
  await screen.findByText(/Saved on Rio · first/);
  expect(screen.queryByDisplayValue("Blank")).toBeNull();
  expect(
    api.mock.calls.filter(([a]) => typeof a === "object" && "Submit" in a),
  ).toHaveLength(1);
});

it.each<[string | null, string]>([
  [null, "Saved locally in Primary."],
  ["pushed", "Saved locally in Primary and synchronized."],
  [
    "sync_failed",
    "Saved locally in Primary. Sync failed. Request sync separately.",
  ],
  ["unknown", "Saved locally in Primary. Sync could not be confirmed."],
  ["skipped", "Saved locally in Primary. Sync was skipped."],
])("shows the Primary receipt with sync status %s", async (sync_status, message) => {
  api.mockImplementation(async (action) =>
    action === "Inspect"
      ? ready
      : { ...ready, result: "committed_local", sync_status },
  );
  open("Frontend");
  fireEvent.change(await screen.findByLabelText("Message"), {
    target: { value: "Record the blank page" },
  });
  fireEvent.click(screen.getByText("Send message"));
  await screen.findByText(message);
  expect(screen.queryByDisplayValue("Record the blank page")).toBeNull();
});

it("retires a clarification when another client restarts conversation", async () => {
  let current = ready;
  api.mockImplementation(async (action) =>
    action === "Inspect" ? current : { ...ready, result: "needs_observation" },
  );
  open("Integration");
  fireEvent.change(await screen.findByLabelText("Message"), {
    target: { value: "Report this" },
  });
  fireEvent.click(screen.getByText("Send message"));
  await screen.findByText(/Reply in the same conversation/);
  fireEvent.change(screen.getByLabelText("Message"), {
    target: { value: "Earlier clarification" },
  });
  current = { ...ready, conversation: "chat-B" };
  await screen.findByText(/conversation changed/i, {}, { timeout: 2500 });
  expect(screen.queryByDisplayValue("Earlier clarification")).toBeNull();
  expect(screen.queryByText(/Reply in the same conversation/)).toBeNull();
  expect(screen.getByText("Send message").matches(":disabled")).toBe(true);
});

it("keeps model input separate and clears stale data on host replacement", async () => {
  let current = ready;
  api.mockImplementation(async (action) =>
    action === "Inspect"
      ? current
      : { ...ready, result: "error", reason: "unavailable" },
  );
  open("Frontend");
  fireEvent.change(await screen.findByLabelText("Message"), {
    target: { value: "Something broke" },
  });
  fireEvent.click(screen.getByText("Send message"));
  await screen.findByRole("alert");
  expect(api).toHaveBeenLastCalledWith(
    { Text: { conversation: "chat-A", text: "Something broke" } },
    "epoch-A",
  );
  current = { ...ready, connection: "epoch-B", host: "Rio B" };
  await screen.findByText("Rio B", {}, { timeout: 2500 });
  expect(screen.queryByDisplayValue("Something broke")).toBeNull();
  expect(
    api.mock.calls.filter(([action]) => action !== "Inspect"),
  ).toHaveLength(1);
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
