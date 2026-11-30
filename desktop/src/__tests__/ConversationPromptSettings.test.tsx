import {
  cleanup,
  fireEvent,
  render,
  screen,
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

it("saves the selected app's two prompt pairs and enforces UTF-8 byte limits", async () => {
  const saved = {
    general: { user_profile: "Existing profile", ai_persona: "" },
    dcs: { user_profile: "", ai_persona: "Existing DCS persona" },
  };
  invoke.mockResolvedValue(saved);
  render(<ConversationPromptSettings session="frontend-session" />);

  const general = await screen.findByRole("group", {
    name: "General Conversation",
  });
  const profile = within(general).getByLabelText("User Profile");
  const save = screen.getByRole("button", { name: "Save prompts" });
  expect(profile).toHaveValue(saved.general.user_profile);
  expect(save).toBeDisabled();

  fireEvent.change(profile, { target: { value: "🛫".repeat(513) } });
  expect(screen.getByRole("alert")).toHaveTextContent("2048 UTF-8 bytes");
  expect(save).toBeDisabled();
  expect(invoke).toHaveBeenCalledTimes(1);

  const userProfile = "🛫".repeat(512);
  fireEvent.change(profile, { target: { value: userProfile } });
  fireEvent.click(save);
  expect(await screen.findByText("Prompts saved.")).toBeVisible();
  expect(invoke).toHaveBeenLastCalledWith("conversation_prompt_settings", {
    session: "frontend-session",
    update: {
      general: { ...saved.general, user_profile: userProfile },
      dcs: saved.dcs,
    },
  });
});

it("keeps a draft after a lost save response and displays a generic error", async () => {
  const saved = {
    general: { user_profile: "", ai_persona: "" },
    dcs: { user_profile: "", ai_persona: "" },
  };
  const text = "Synthetic prompt from failed request";
  invoke.mockResolvedValueOnce(saved).mockRejectedValueOnce(new Error(text));
  render(<ConversationPromptSettings session="integration-session" />);

  const dcs = await screen.findByRole("group", { name: "DCS" });
  const persona = within(dcs).getByLabelText("AI Persona");
  fireEvent.change(persona, { target: { value: text } });
  fireEvent.click(screen.getByRole("button", { name: "Save prompts" }));
  expect(await screen.findByRole("status")).toHaveTextContent(
    "Could not confirm that prompts were saved.",
  );
  expect(screen.getByRole("status")).not.toHaveTextContent(text);
  expect(persona).toHaveValue(text);
  expect(invoke).toHaveBeenCalledTimes(2);
});
