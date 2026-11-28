import { Channel, invoke } from "/tauri/core.js";

const envResource = { resource: "runtime_environment" };
let generation = 0;
let presentation;
let observation;
let observationArgs;
let observationAttempt = 0;
let documentId;

function check(condition, label) {
  if (!condition) throw new Error(label);
}

async function rejects(effect, code) {
  try {
    await effect;
  } catch (error) {
    check(!code || (error?.code ?? error) === code, `Expected ${code}`);
    return;
  }
  throw new Error("Retired or unsupported request unexpectedly succeeded");
}

async function openSelection() {
  const visibility = await invoke("get_settings_presentation_visibility");
  check(visibility.visible, "Frontend window is hidden");
  presentation = await invoke("open_frontend_settings", {
    viewGeneration: ++generation,
    presentationRevision: visibility.revision,
  });
}

async function observe() {
  if (!documentId) {
    documentId = Array.from(
      crypto.getRandomValues(new Uint8Array(16)),
      (byte) => byte.toString(16).padStart(2, "0"),
    ).join("");
    Object.defineProperty(window, "__KIKI_NATIVE_STATE_DOCUMENT_ID__", {
      value: documentId,
    });
  }
  const token = crypto.randomUUID();
  observationArgs = { token, attempt: ++observationAttempt, documentId };
  let timer;
  try {
    await new Promise((resolve, reject) => {
      timer = setTimeout(
        () => reject(new Error("DCS observation did not hydrate")),
        8000,
      );
      const channel = new Channel(() => {
        void invoke("read_frontend_dcs", { token }).then((messages) => {
          if (
            messages.some(
              (message) =>
                message.kind === "state" &&
                message.status === "current" &&
                message.state,
            )
          )
            resolve();
        }, reject);
      });
      observation = invoke("observe_frontend_dcs", {
        ...observationArgs,
        channel,
      });
      void observation.then(
        () => reject(new Error("DCS observation ended before hydration")),
        reject,
      );
    });
  } finally {
    clearTimeout(timer);
  }
}

const steps = {
  async isolated() {
    await openSelection();
    await rejects(
      invoke("select_local_integration_target", { session: presentation }),
      "Local Integration target is unavailable",
    );
    await invoke("close_frontend_settings", { session: presentation });
  },
  async repair(port) {
    const previous = await invoke("configuration_read", {
      resource: envResource,
    });
    const document = previous.document;
    document.value["core.http-port"] = String(port);
    const result = await invoke("configuration_update", {
      update: {
        resource: envResource,
        expected_revision: previous.revision,
        document,
      },
    });
    check(result.status === "committed", "Integration did not commit repair");
    const current = await invoke("configuration_read", {
      resource: envResource,
    });
    check(
      current.revision !== previous.revision,
      "Repair did not advance revision",
    );
    check(
      current.document.value["core.http-port"] === String(port),
      "Repaired port did not persist",
    );
  },
  async restart() {
    await invoke("start_core");
  },
  async select() {
    await openSelection();
    const selected = await invoke("select_local_integration_target", {
      session: presentation,
    });
    check(selected.selected, "Local Integration target was not selected");
    const visibility = await invoke("get_settings_presentation_visibility");
    await rejects(
      invoke("open_settings_session", {
        viewGeneration: ++generation,
        presentationRevision: visibility.revision,
      }),
      "command_unavailable",
    );
    await rejects(
      invoke("settings_action", {
        session: presentation,
        action: { action: "read", resource: envResource },
      }),
      "command_unavailable",
    );
    await rejects(
      invoke("configuration_update", {
        update: {
          resource: envResource,
          expected_revision: "fixture",
          document: { kind: "runtime_environment", value: {} },
        },
      }),
      "command_unavailable",
    );
  },
  async close() {
    await invoke("stop_frontend_dcs", observationArgs);
    await observation;
  },
  async shutdownFailure() {
    const deadline = performance.now() + 5000;
    do {
      const title = await invoke("plugin:window|title", { label: "main" });
      if (title === "Kiki — Shutdown failed") return;
      await pause();
    } while (performance.now() < deadline);
    throw new Error("Failed retirement did not appear in the window title");
  },
  observe,
  reobserve: observe,
};

const pause = () => new Promise((resolve) => setTimeout(resolve, 75));
const report = async (data) => {
  const response = await fetch("/receipt", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(data),
  });
  check(response.ok, "Fixture receipt rejected");
};

async function run() {
  const token = document.querySelector("meta[name=fixture]").content;
  const mode = (await invoke("get_bootstrap")).current_mode;
  await report({ token, mode, event: "bootstrap" });
  let completed;
  for (;;) {
    const command = await (
      await fetch(`/step?token=${token}&mode=${mode}`)
    ).json();
    if (!command || command.step === completed) {
      await pause();
      continue;
    }
    try {
      await steps[command.step](command.port);
      await report({ token, mode, event: command.step });
    } catch (error) {
      await report({
        token,
        mode,
        event: command.step,
        error: String(error?.message ?? error),
      });
    }
    completed = command.step;
  }
}

run().catch((error) => console.error(error));
