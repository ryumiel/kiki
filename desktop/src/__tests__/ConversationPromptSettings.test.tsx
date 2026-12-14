import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import "@testing-library/jest-dom/vitest";
import { afterEach, expect, it, vi } from "vitest";
import { ConversationPromptSettings } from "../components/settings/ConversationPromptSettings";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("../core/invoke", () => ({ invokeCommand: invoke }));
afterEach(() => {
  cleanup();
  invoke.mockReset();
});
function deferred() {
  let resolve!: (value: unknown) => void;
  const promise = new Promise<unknown>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}
const pair = { user_profile: "", ai_persona: "" };
const record = (name: string) => ({
  result: "ok",
  revision: name,
  settings: { ...pair, user_profile: name, response_detail: "brief" },
});
function mount(rio: string) {
  const state = {
    target: { rio, connection: "1" } as {
      rio: string;
      connection: string;
    } | null,
    read: record("A"),
    put: vi.fn(),
    dcs: vi.fn(),
  };
  invoke.mockImplementation(async (command, args) => {
    switch (command) {
      case "general_settings_target":
        return state.target;
      case "general_settings_request":
        return args.update ? state.put(args) : state.read;
      case "conversation_prompt_settings":
        return args.update ? state.dcs(args.update) : pair;
      default:
        throw Error(command);
    }
  });
  render(<ConversationPromptSettings session="test" />);
  return state;
}
const general = () =>
  within(screen.getByRole("group", { name: "General Conversation" }));
const save = () => general().getByText("Save to Rio");
const change = (element: HTMLElement, value: string) =>
  fireEvent.change(element, { target: { value } });
const focus = () => fireEvent(window, new Event("focus"));

it("saves the complete revisioned record and preserves later edits through an acknowledgement", async () => {
  const state = mount("first");
  const profile = await screen.findByDisplayValue("A");
  change(profile, "🛫".repeat(513));
  expect(save()).toBeDisabled();
  expect(screen.getByRole("alert")).toHaveTextContent("2048 UTF-8");
  change(profile, "New");
  change(general().getByLabelText("AI Persona"), "Calm");
  change(general().getByLabelText("Response Detail"), "detailed");
  const pending = deferred();
  state.put.mockReturnValue(pending.promise);
  fireEvent.click(save());
  const settings = {
    user_profile: "New",
    ai_persona: "Calm",
    response_detail: "detailed",
  };
  expect(state.put).toHaveBeenCalledWith({
    session: "test",
    target: state.target,
    update: { expected_revision: "A", settings },
  });
  change(profile, "Later");
  pending.resolve({ result: "ok", revision: "B", settings });
  await screen.findByText(/New edits are unsaved/);
  expect(profile).toHaveValue("Later");
  expect(save()).toBeEnabled();
  expect(state.dcs).not.toHaveBeenCalled();
});
it("requires explicit reconciliation and a fresh revision after conflict", async () => {
  const state = mount("second");
  const input = await screen.findByDisplayValue("A");
  change(input, "Mine");
  state.read = record("Theirs");
  state.put
    .mockResolvedValueOnce({ result: "conflict" })
    .mockResolvedValueOnce(record("Mine"));
  fireEvent.click(save());
  await screen.findByText("User Profile: Theirs");
  expect(input).toHaveValue("Mine");
  expect(save()).toBeDisabled();
  fireEvent.click(screen.getByText("Keep my edits"));
  fireEvent.click(save());
  await screen.findByText("Saved to Rio.");
  expect(state.put.mock.calls[1][0].update.expected_revision).toBe("Theirs");
});
it("does not confirm or repeat a lost save even if the read matches", async () => {
  const state = mount("third");
  change(await screen.findByDisplayValue("A"), "B");
  state.read = record("B");
  state.put.mockRejectedValue(new Error("private"));
  fireEvent.click(save());
  await screen.findByText("User Profile: B");
  expect(screen.getByRole("status")).toHaveTextContent("Save unconfirmed");
  expect(state.put).toHaveBeenCalledTimes(1);
  expect(save()).toBeDisabled();
});
it("isolates drafts and late replies across disconnect, host switch and return", async () => {
  const state = mount("fourth");
  change(await screen.findByDisplayValue("A"), "Offline draft");
  const pending = deferred();
  state.put.mockReturnValue(pending.promise);
  fireEvent.click(save());
  state.target = null;
  focus();
  await waitFor(() =>
    expect(screen.getByText(/Settings unavailable/)).toBeVisible(),
  );
  expect(save()).toBeDisabled();
  state.target = { rio: "other", connection: "2" };
  state.read = record("Other profile");
  focus();
  await screen.findByDisplayValue("Other profile");
  await act(async () => pending.resolve(record("Offline draft")));
  expect(screen.queryByText("Saved to Rio.")).toBeNull();
  expect(screen.queryByDisplayValue("Offline draft")).toBeNull();
  state.target = { rio: "fourth", connection: "3" };
  state.read = record("A");
  focus();
  await screen.findByDisplayValue("Offline draft");
  await waitFor(() => expect(save()).toBeEnabled());
  expect(state.put).toHaveBeenCalledTimes(1);
});
it("keeps local DCS editing available without any paired Rio", async () => {
  const state = mount("fifth");
  state.target = null;
  const dcs = within(screen.getByRole("group", { name: "DCS" }));
  change(await dcs.findByLabelText("AI Persona"), "Local");
  fireEvent.click(dcs.getByText("Save DCS prompts"));
  await dcs.findByText("DCS prompts saved.");
  expect(state.dcs).toHaveBeenCalledWith({ ...pair, ai_persona: "Local" });
  expect(state.put).not.toHaveBeenCalled();
});

it("rereads a reconnected Rio without losing edits made offline", async () => {
  const state = mount("sixth");
  const profile = await screen.findByDisplayValue("A");
  state.target = null;
  focus();
  await screen.findByText(/Settings unavailable/);
  change(profile, "New offline value");
  expect(save()).toBeDisabled();
  state.read = record("Another edit");
  state.target = { rio: "sixth", connection: "4" };
  focus();
  await screen.findByText("User Profile: Another edit");
  expect(profile).toHaveValue("New offline value");
  expect(save()).toBeDisabled();
  fireEvent.click(screen.getByText("Use Rio settings"));
  expect(profile).toHaveValue("Another edit");
  expect(state.put).not.toHaveBeenCalled();
});

it("keeps DCS edits after a local save error and does not expose diagnostics", async () => {
  const state = mount("seventh");
  const dcs = within(screen.getByRole("group", { name: "DCS" }));
  const profile = await dcs.findByLabelText("User Profile");
  state.dcs.mockRejectedValue(new Error("private filesystem details"));
  change(profile, "Local draft");
  fireEvent.click(dcs.getByText("Save DCS prompts"));
  await dcs.findByText("Could not confirm that DCS prompts were saved.");
  expect(profile).toHaveValue("Local draft");
  expect(screen.queryByText(/private filesystem/)).toBeNull();
  expect(state.put).not.toHaveBeenCalled();
});
