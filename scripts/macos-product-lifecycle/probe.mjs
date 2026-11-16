import { Channel, invoke } from "/tauri/core.js";

const envResource = { resource: "runtime_environment" };
let generation = 0;
let presentation;
let attachment;
let retired;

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

async function open(attach = true) {
  const visibility = await invoke("get_settings_presentation_visibility");
  check(visibility.visible, "Settings window is hidden");
  const args = {
    viewGeneration: ++generation,
    presentationRevision: visibility.revision,
  };
  presentation = await invoke("open_frontend_settings", args);
  if (attach) attachment = await invoke("open_settings_session", args);
}

const action = (request, session = attachment.session_id) =>
  invoke("settings_action", { session, action: request });

async function readEnvironment() {
  const result = await action({ action: "read", resource: envResource });
  check(result.result === "read", "Missing authorized environment read");
  return result.value;
}

async function verifyObservation() {
  const nonce = Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
  Object.defineProperty(window, "__KIKI_NATIVE_STATE_DOCUMENT_ID__", {
    value: nonce,
  });
  const token = crypto.randomUUID();
  let timer;
  let observation;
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
          ) {
            resolve();
          }
        }, reject);
      });
      observation = invoke("observe_frontend_dcs", {
        token,
        attempt: 1,
        documentId: nonce,
        channel,
      });
      void observation.then(
        () => reject(new Error("DCS observation ended before hydration")),
        reject,
      );
    });
  } finally {
    clearTimeout(timer);
    await invoke("stop_frontend_dcs", { token, attempt: 1, documentId: nonce });
    await observation;
  }
}

const steps = {
  async isolated() {
    await open(false);
    await rejects(
      invoke("select_local_integration_target", { session: presentation }),
      "Local Integration target is unavailable",
    );
    await invoke("close_frontend_settings", { session: presentation });
  },
  async repair(port) {
    const previous = await readEnvironment();
    const document = previous.document;
    document.value["core.http-port"] = String(port);
    const update = {
      action: "update",
      update: {
        resource: envResource,
        expected_revision: previous.revision,
        document,
      },
    };
    const result = await action(update);
    check(
      result.result === "commit" && result.value.status === "committed",
      "Configuration owner did not commit repair",
    );
    const current = await readEnvironment();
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
  async attach() {
    await open(false);
    const selected = await invoke("select_local_integration_target", {
      session: presentation,
    });
    check(selected.selected, "Local Integration target was not selected");
    await open();
    await readEnvironment();
  },
  async close(port) {
    const read = await readEnvironment();
    check(
      read.document.value["core.http-port"] === String(port),
      "Frontend did not read the committed Integration repair",
    );
    check(
      attachment.temporary === "unsupported",
      "Production temporary support advertised",
    );
    await verifyObservation();
    const choices = await action({
      action: "choices",
      category: "capabilities",
    });
    check(
      choices.result === "choices" &&
        choices.value.supported_kinds.length === 0 &&
        choices.value.entries.length === 0,
      "Capability discovery advertised an unregistered adapter",
    );
    const snapshot = await action({ action: "lease_read", lease_id: null });
    check(
      snapshot.result === "lease_status" && snapshot.value.leases.length === 0,
      "Unexpected retained lease in the production Settings session",
    );
    const selection = { id: "probe-device", generation: "probe-generation" };
    for (const [kind, parameters] of Object.entries({
      capture_test: { input: selection },
      binding_listen: {
        gamepad: selection,
        aircraft_key: "F-14",
        slot: "TX1",
        draft_id: "probe-draft",
        expected_revision: "probe-revision",
      },
      sample_playback: { output: selection, sample: selection },
      vr_preview: { draft_id: "probe-draft", settings: {} },
    })) {
      await rejects(
        action({
          action: "acquire",
          acquire_request_id: "probe-" + kind,
          parameters: { kind, parameters },
        }),
        "unsupported",
      );
    }
    retired = attachment.session_id;
    await invoke("close_frontend_settings", { session: presentation });
    await rejects(
      action({ action: "read", resource: envResource }, retired),
      "unavailable",
    );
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
  async reopen() {
    await open();
    check(
      attachment.session_id !== retired,
      "Reopen reused retired settings identity",
    );
    await readEnvironment();
    await rejects(
      action({ action: "lease_read", lease_id: null }, retired),
      "unavailable",
    );
    // Keep the successor attached so normal Frontend Quit must retire it.
  },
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
