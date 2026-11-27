// @vitest-environment node
import { build } from "vite";
import { expect, it } from "vitest";

const path = (name: string) =>
  decodeURIComponent(new URL(name, import.meta.url).pathname).replace(
    /^\/([A-Za-z]:)/,
    "$1",
  );
const normalize = (value: string) => value.replace(/\\/g, "/");
it("builds the shared conversation screen in an isolated passive graph", async () => {
  const modules: string[] = [];
  await build({
    configFile: path("../../preview/conversation.vite.config.ts"),
    logLevel: "silent",
    plugins: [
      {
        name: "inspect-conversation",
        generateBundle() {
          modules.push(...this.getModuleIds());
        },
      },
    ],
  });
  expect(modules.some((id) => id.endsWith("ConversationView.tsx"))).toBe(true);
  expect(modules.some((id) => id.endsWith("ClientTranscript.tsx"))).toBe(true);
  expect(
    modules.filter((id) =>
      /\/src\/core\/|@tauri|test-support|\/ClientView\.tsx|SettingsModule|settingsHost/.test(
        normalize(id),
      ),
    ),
  ).toEqual([]);
}, 30000);
it("keeps actual-host controller proof in a separate mocked-transport graph", async () => {
  const modules: string[] = [];
  await build({
    configFile: path("../../preview/conversation-host.vite.config.ts"),
    logLevel: "silent",
    plugins: [
      {
        name: "inspect-conversation-host",
        generateBundle() {
          modules.push(...this.getModuleIds());
        },
      },
    ],
  });
  expect(modules.some((id) => id.endsWith("ClientView.tsx"))).toBe(true);
  expect(modules.some((id) => id.endsWith("nativeStateObservation.ts"))).toBe(
    true,
  );
  expect(modules.some((id) => id.endsWith("conversationTransport.ts"))).toBe(
    true,
  );
  expect(
    modules.filter((id) => /node_modules\/@tauri/.test(normalize(id))),
  ).toEqual([]);
}, 30000);
