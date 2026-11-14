import type { AudioStatusSnapshot } from "../../desktop/src/contracts/AudioStatusSnapshot";
import type { NativeStateEnvelope } from "../../desktop/src/contracts/NativeStateEnvelope";
import { nativeClientProjection as projection } from "../../desktop/src/core/nativeStateObservation";

async function report(event: object) {
  const response = await fetch("/540-observation", {
    method: "POST",
    body: JSON.stringify(event),
  });
  if (!response.ok)
    throw new Error(`Probe report rejected: ${response.status}`);
}
const control = (kind: string) => report({ control: true, kind });
const snapshot = () => projection.getState().envelope?.snapshot;
const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
const button = (label: string) =>
  Array.from(
    document.querySelectorAll<HTMLButtonElement>("ion-button, button"),
  ).find((item) => item.textContent?.trim() === label);
function check(condition: unknown, description: string): asserts condition {
  if (!condition) throw new Error(description);
}
function click(label: string) {
  const control = button(label);
  check(control && !control.disabled, `Expected enabled ${label}`);
  control.click();
}
async function until(read: () => unknown, description: string) {
  const deadline = performance.now() + 8000;
  while (!read() && performance.now() < deadline) await pause(25);
  check(read(), description);
}
type InvokeArgs = { request?: { action?: string }; subscriptionId?: string };
declare global {
  interface Window {
    qualificationInvoke?: (
      command: string,
      args: InvokeArgs | undefined,
      invoke: () => Promise<unknown>,
    ) => Promise<unknown>;
  }
}
const commands: string[] = [];
let reads = 0;
let maxReads = 0;
let armed = false;
let held = false;
let passiveAudio:
  | Pick<AudioStatusSnapshot, "session" | "engine" | "engine_running">
  | undefined;
let cancelNextReservation = false;
let endSettled = 0;
const timing: Array<{ action: string; elapsedMs: number; outcome: string }> =
  [];
window.qualificationInvoke = async (command, args, invoke) => {
  commands.push(command);
  const begin = performance.now();
  const read = command === "read_native_state";
  const action =
    command === "client_owned_effect" ? args?.request?.action : undefined;
  if (read) maxReads = Math.max(maxReads, ++reads);
  let outcome = "ok";
  try {
    const result = await invoke();
    if (command === "get_audio_status") {
      const { session, engine, engine_running } = result as AudioStatusSnapshot;
      passiveAudio = { session, engine, engine_running };
    }
    if (action === "reserve" && cancelNextReservation) {
      cancelNextReservation = false;
      click("End");
    }
    if (
      read &&
      armed &&
      (result as NativeStateEnvelope).snapshot.transcript.some((entry) =>
        entry.text.startsWith("qualification large"),
      )
    ) {
      armed = false;
      held = true;
      const beganHold = performance.now();
      await report({ event: "hold_started", at: Date.now() });
      await control("burst");
      await pause(800);
      await report({
        event: "held",
        heldMs: performance.now() - beganHold,
        at: Date.now(),
        reads,
        transcript: snapshot()?.transcript.length,
      });
    }
    return result;
  } catch (error) {
    outcome = error instanceof Error ? error.message : JSON.stringify(error);
    throw error;
  } finally {
    if (read) reads--;
    if (command === "client_end") endSettled++;
    if (action)
      timing.push({ action, elapsedMs: performance.now() - begin, outcome });
  }
};
const hasText = (text: string) => document.body.textContent?.includes(text);
async function run() {
  await until(
    () =>
      document.visibilityState === "visible" &&
      button("Start")?.disabled === false &&
      snapshot()?.authorized,
    "foreground idle readiness",
  );
  const id = projection.getState().envelope?.identity.subscription_id;
  check(id, "No passive subscription");
  await pause(500);
  check(
    snapshot()?.operation_active === false &&
      snapshot()?.ptt_pressed === false &&
      !commands.includes("client_owned_effect"),
    "passive owner allocated operation",
  );
  await report({
    event: "passive",
    subscription: id,
    commands: [...commands],
    audio: passiveAudio,
  });
  click("Start");
  await until(
    () => snapshot()?.operation_active && snapshot()?.provider_ready,
    "Start admission",
  );
  await control("small");
  await until(() => hasText("qualification small"), "small visible reply");
  armed = true;
  await control("large");
  await until(
    () => hasText("qualification final marker"),
    "final marker visible",
  );
  check(
    hasText(`qualification large ${"가".repeat(4050)}`),
    "large visible reply",
  );
  check(
    held &&
      maxReads === 1 &&
      id === projection.getState().envelope?.identity.subscription_id &&
      commands.filter((command) => command === "subscribe_native_state")
        .length === 1,
    "subscription or serial read changed",
  );
  await report({
    event: "converged",
    subscription: id,
    largeBytes: new TextEncoder().encode(
      `qualification large ${"가".repeat(4050)}`,
    ).length,
    maxReads,
    timings: [...timing],
  });
  click("End");
  await until(
    () =>
      snapshot()?.operation_active === false &&
      button("Start")?.disabled === false,
    "End retires operation",
  );
  const beginCount = timing.filter(({ action }) => action === "begin").length;
  const cleanupCount = timing.filter(
    ({ action }) => action === "cleanup",
  ).length;
  const endCount = endSettled;
  cancelNextReservation = true;
  click("Start");
  await until(
    () =>
      endSettled > endCount &&
      timing.filter(({ action }) => action === "cleanup").length >
        cleanupCount &&
      button("Start")?.disabled === false,
    "End retires the reserved token",
  );
  check(
    snapshot()?.operation_active === false,
    "Canceled reservation became active",
  );
  check(
    timing.filter(({ action }) => action === "begin").length === beginCount,
    "Canceled reservation submitted Begin",
  );
  await report({ event: "reservation_canceled" });
  click("Start");
  await until(() => snapshot()?.operation_active, "explicit restart");
  click("End");
  await until(() => snapshot()?.operation_active === false, "final retirement");
  await report({ event: "pass", commands, timing });
}
void run().catch((error) =>
  report({ event: "fail", message: String(error), commands, timing }),
);
