// @vitest-environment node
import { build, createServer } from "vite";
import { expect, it } from "vitest";

function fileURLToPath(url: URL): string {
  return decodeURIComponent(url.pathname).replace(/^\/([A-Za-z]:)/, "$1");
}
const desktop = fileURLToPath(new URL("../..", import.meta.url));
const productionConfig = fileURLToPath(
  new URL("../../vite.config.ts", import.meta.url),
);
const previewConfig = fileURLToPath(
  new URL("../../preview/vite.config.ts", import.meta.url),
);
const normalize = (id: string) => id.replace(/\\/g, "/");

it("keeps native initialization out of the entire preview build graph", async () => {
  const modules: string[] = [];
  const output = await build({
    configFile: previewConfig,
    logLevel: "silent",
    plugins: [
      {
        name: "inspect-preview-graph",
        generateBundle() {
          modules.push(...this.getModuleIds());
        },
      },
    ],
  });
  expect(modules.some((id) => id.endsWith("RuntimeSettingsView.tsx"))).toBe(
    true,
  );
  expect(modules.some((id) => id.endsWith("AircraftPttView.tsx"))).toBe(true);
  expect(
    modules.filter((id) =>
      /SettingsModule|settingsHost|\/core\/|@tauri|test-support/.test(
        normalize(id),
      ),
    ),
  ).toEqual([]);
  expect(output).toBeDefined();
}, 30000);

it("keeps connected observation, flight store and capability API out of populated DCS preview graph", async () => {
  const modules: string[] = [];
  await build({
    configFile: previewConfig,
    logLevel: "silent",
    build: {
      rollupOptions: {
        input: fileURLToPath(
          new URL("../../preview/dcs.html", import.meta.url),
        ),
      },
    },
    plugins: [
      {
        name: "inspect-dcs-preview-graph",
        generateBundle() {
          modules.push(...this.getModuleIds());
        },
      },
    ],
  });
  for (const name of [
    "DcsObservationScreen.tsx",
    "RadioPanel.tsx",
    "CallabilityPanel.tsx",
  ])
    expect(modules.some((id) => id.endsWith(name))).toBe(true);
  expect(
    modules.filter((id) =>
      /DcsObservationView|RadioPanelView|CallabilityView|\/stores\/|\/core\/|@tauri|test-support/.test(
        normalize(id),
      ),
    ),
  ).toEqual([]);
}, 30000);

it("excludes preview and fake modules and entries from the production graph/output", async () => {
  const modules: string[] = [];
  const result = await build({
    root: desktop,
    configFile: productionConfig,
    logLevel: "silent",
    build: { write: false },
    plugins: [
      {
        name: "inspect-production-graph",
        generateBundle() {
          modules.push(...this.getModuleIds());
        },
      },
    ],
  });
  expect(modules.some((id) => id.endsWith("RuntimeSettingsView.tsx"))).toBe(
    true,
  );
  expect(modules.some((id) => id.endsWith("DcsObservationScreen.tsx"))).toBe(
    true,
  );
  expect(
    modules.filter((id) => /\/(preview|test-support)\//.test(normalize(id))),
  ).toEqual([]);
  const outputs = Array.isArray(result) ? result : [result];
  const entries = outputs.flatMap((bundle) =>
    "output" in bundle ? bundle.output : [],
  );
  expect(
    entries
      .filter((entry) => entry.type === "chunk" && entry.isEntry)
      .map((entry) => entry.name),
  ).toEqual(["index"]);
  expect(
    entries.some((entry) => /preview|scenario|fake/i.test(entry.fileName)),
  ).toBe(false);
}, 60000);

it("refuses preview/fake source paths on normal development URLs", async () => {
  const server = await createServer({
    root: desktop,
    configFile: productionConfig,
    logLevel: "silent",
    server: { port: 0, strictPort: false, host: "127.0.0.1", hmr: false },
  });
  try {
    await server.listen();
    const base = server.resolvedUrls?.local[0];
    expect(base).toBeDefined();
    for (const path of [
      "preview/index.html",
      "preview/main.tsx",
      "preview/scenarios.ts",
      "preview/dcs.html",
      "preview/dcs.tsx",
      "preview/dcs-scenarios.ts",
      "preview/hosts.html",
      "preview/hosts.tsx",
      "preview/hostsTransport.ts",
      "test-support/runtimeSettingsFake.ts",
      `@fs/${normalize(desktop)}/preview/main.tsx`,
      "%70review/main.tsx",
    ]) {
      expect((await fetch(new URL(path, base))).status).toBe(404);
    }
    expect((await fetch(new URL("/", base))).status).toBe(200);
  } finally {
    await server.close();
  }
}, 30000);

it("builds actual hosts in a separate graph with real App, Ionic and explicit scripted native substitutes", async () => {
  const modules: string[] = [];
  await build({
    configFile: fileURLToPath(
      new URL("../../preview/hosts.vite.config.ts", import.meta.url),
    ),
    logLevel: "silent",
    plugins: [
      {
        name: "inspect-actual-host-graph",
        generateBundle() {
          modules.push(...this.getModuleIds());
        },
      },
    ],
  });
  for (const name of [
    "/src/App.tsx",
    "/src/components/ClientView.tsx",
    "/src/core/useSettingsSession.ts",
    "/src/core/settingsHost.ts",
    "/test-support/runtimeSettingsFake.ts",
  ]) {
    expect(
      modules.some((id) => normalize(id).endsWith(name)),
      name,
    ).toBe(true);
  }
  expect(modules.some((id) => normalize(id).includes("@ionic/react"))).toBe(
    true,
  );
  expect(
    modules.some((id) => normalize(id).endsWith("/preview/main.tsx")),
  ).toBe(false);
}, 60000);
