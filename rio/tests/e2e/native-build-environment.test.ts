import { afterEach, expect, it, vi } from "vitest";

const cargo = vi.hoisted(() => ({ spawnSync: vi.fn() }));
vi.mock("node:child_process", async (original) => ({
  ...(await original<typeof import("node:child_process")>()),
  spawnSync: cargo.spawnSync,
}));

const host = process;
const variables = [
  "DEVELOPER_DIR",
  "CARGO_NET_OFFLINE",
  "CARGO_INCREMENTAL",
  "RUSTC_WRAPPER",
  "RUSTC_WORKSPACE_WRAPPER",
] as const;

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.resetModules();
  cargo.spawnSync.mockReset();
});

it.each([
  {
    name: "selected controls",
    values: {
      DEVELOPER_DIR: "/selected/Xcode.app/Contents/Developer",
      CARGO_NET_OFFLINE: "true",
      CARGO_INCREMENTAL: "0",
      RUSTC_WRAPPER: "/selected/wrapper",
      RUSTC_WORKSPACE_WRAPPER: "/selected/workspace-wrapper",
    },
  },
  {
    name: "intentional empty wrappers",
    values: {
      DEVELOPER_DIR: "/selected/Xcode.app/Contents/Developer",
      CARGO_NET_OFFLINE: "true",
      CARGO_INCREMENTAL: "0",
      RUSTC_WRAPPER: "",
      RUSTC_WORKSPACE_WRAPPER: "",
    },
  },
  { name: "absent controls", values: {} },
])("nested Cargo preserves $name without ambient credentials", async ({
  values,
}) => {
  const stopped = new Error("captured Cargo before any peer allocation");
  const scoped = Object.create(host) as NodeJS.Process;
  Object.defineProperties(scoped, {
    platform: { value: "darwin" },
    arch: { value: "arm64" },
    argv: { value: [host.execPath, "native-client.ts"] },
    env: {
      value: {
        PATH: host.env.PATH,
        HOME: host.env.HOME,
        ...values,
        XAI_API_KEY: "must-not-forward",
        UNRELATED_BUILD_SETTING: "must-not-forward",
      },
    },
  });
  scoped.on = vi.fn<typeof host.on>().mockReturnValue(scoped);
  scoped.off = vi.fn<typeof host.off>().mockReturnValue(scoped);
  vi.stubGlobal("process", scoped);
  vi.spyOn(console, "log").mockImplementation(() => {});
  const failure = vi.spyOn(console, "error").mockImplementation(() => {});
  cargo.spawnSync.mockImplementation(() => {
    throw stopped;
  });

  // Execute the real script through its real builtBinary/spawnSync call site.
  // The capture stops before Cargo or any native peer can actually launch.
  await import("../sim/native-client");
  await vi.waitFor(() => expect(failure).toHaveBeenCalledWith(stopped));
  expect(cargo.spawnSync).toHaveBeenCalledTimes(1);
  const [command, args, options] = cargo.spawnSync.mock.calls[0];
  expect(command).toBe("cargo");
  expect(args).toContain("--locked");
  expect(options.env.CARGO_BUILD_JOBS).toBe("2");
  expect(options.env).not.toHaveProperty("XAI_API_KEY");
  expect(options.env).not.toHaveProperty("UNRELATED_BUILD_SETTING");

  // Exercise Node's actual spawn environment semantics: undefined is omitted,
  // while an explicitly empty wrapper override remains present and empty.
  const actual =
    await vi.importActual<typeof import("node:child_process")>(
      "node:child_process",
    );
  const child = actual.spawnSync(
    host.execPath,
    [
      "-e",
      `const keys=${JSON.stringify(variables)};console.log(JSON.stringify(Object.fromEntries(keys.map(key=>[key,{present:Object.hasOwn(process.env,key),value:process.env[key]}]))));`,
    ],
    { env: options.env, encoding: "utf8" },
  );
  expect(child.status).toBe(0);
  const observed = JSON.parse(child.stdout);
  for (const key of variables) {
    const expected = (values as NodeJS.ProcessEnv)[key];
    expect(observed[key]).toEqual(
      expected === undefined
        ? { present: false }
        : { present: true, value: expected },
    );
  }
});
