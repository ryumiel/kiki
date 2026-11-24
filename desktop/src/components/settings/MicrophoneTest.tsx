import { useCallback, useEffect, useReducer, useRef, useState } from "react";
import profile from "../../../../contracts/integration-admin-profile.json";
import type { LeaseStatus } from "../../contracts/LeaseStatus";
import type { SettingsChoices } from "../../contracts/SettingsChoices";
import type { SettingsSelection } from "../../contracts/SettingsSelection";
import type { SettingsHostAdapter } from "../../core/settingsHost";
import { useSettingsNavigation } from "./SettingsNavigation";

type Attempt = {
  request: string;
  input: SettingsSelection;
  label: string;
  lease: string | null;
  status: LeaseStatus | null;
  stopping: boolean;
  releasing: boolean;
  releaseAttempted: boolean;
  message: string | null;
};

function code(error: unknown): string | undefined {
  return typeof error === "object" && error !== null && "code" in error
    ? String(error.code)
    : undefined;
}

function describe(attempt: Attempt): string {
  if (attempt.status?.outcome === "failed")
    return "Microphone test failed or the selected input became unavailable.";
  if (attempt.status?.state === "retired") return "Microphone test stopped.";
  if (attempt.message) return attempt.message;
  if (attempt.stopping || attempt.status?.state === "retiring")
    return "Stopping microphone test…";
  if (attempt.status?.state === "running")
    return attempt.status.result
      ? "Microphone test is receiving audio levels."
      : "Microphone started; waiting for audio levels…";
  return "Starting microphone test…";
}

/** Both settings roles use the same scoped Integration lease and level result. */
export function MicrophoneTest({ adapter }: { adapter: SettingsHostAdapter }) {
  const session = adapter.sessionId;
  const current = useRef<Attempt | null>(null);
  const mounted = useRef(false);
  const [choices, setChoices] = useState<SettingsChoices | null>(null);
  const [selection, setSelection] = useState("");
  const [notice, setNotice] = useState<string | null>(null);
  const [refreshChoices, setRefreshChoices] = useState(0);
  const [, render] = useReducer((n: number) => n + 1, 0);
  const attempt = current.current;
  const active = attempt !== null && attempt.status?.state !== "retired";
  const supported = choices?.supported_kinds.includes("capture_test") ?? false;

  // biome-ignore lint/correctness/useExhaustiveDependencies: A changed host/session retires every in-flight attempt.
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      current.current = null;
      // Native presentation retirement fences even pending acquisitions.
    };
  }, [adapter, session]);

  // biome-ignore lint/correctness/useExhaustiveDependencies: The explicit refresh revision repeats discovery without replaying acquisition.
  useEffect(() => {
    let valid = true;
    setChoices(null);
    setSelection("");
    void adapter.settingsChoices(session, "audio_input").then(
      (reply) => {
        if (valid) setChoices(reply);
      },
      () => {
        if (valid)
          setNotice("Microphone inputs unavailable. Refresh to retry.");
      },
    );
    return () => {
      valid = false;
    };
  }, [adapter, session, refreshChoices]);

  const health = choices?.admission_health;
  useEffect(() => {
    if (!health || health === "available") return;
    let valid = true;
    let pending = false;
    async function pollHealth() {
      if (pending) return;
      pending = true;
      try {
        const reply = await adapter.settingsChoices(session, "capabilities");
        if (valid)
          setChoices(
            (previous) =>
              previous && {
                ...previous,
                admission_health: reply.admission_health,
              },
          );
      } catch {
        // Preserve the last coarse health; a failed read cannot clear custody.
      } finally {
        pending = false;
      }
    }
    const timer = window.setInterval(
      () => void pollHealth(),
      profile.limits.min_refresh_interval_ms,
    );
    return () => {
      valid = false;
      window.clearInterval(timer);
    };
  }, [adapter, health, session]);

  const release = useCallback(
    async (target: Attempt) => {
      if (!target.lease || target.releaseAttempted) return;
      target.releaseAttempted = true;
      target.releasing = true;
      try {
        await adapter.releaseTemporary(session, target.lease);
        target.message = null;
      } catch {
        target.message =
          "Stop response unavailable. Checking cleanup; Stop can be retried.";
      } finally {
        target.releasing = false;
        if (mounted.current && current.current === target) render();
      }
    },
    [adapter, session],
  );

  useEffect(() => {
    if (!active) return;
    let disposed = false;
    let pending = false;
    async function poll() {
      const target = current.current;
      if (!target || pending) return;
      pending = true;
      try {
        const reply = await adapter.readTemporary(session, null);
        if (disposed || current.current !== target) return;
        const status = reply.leases.find(
          (row) =>
            row.kind === "capture_test" &&
            row.acquire_request_id === target.request,
        );
        if (!status || (target.lease && status.lease_id !== target.lease))
          return;
        target.status = status;
        target.lease = status.lease_id;
        if (status.state !== "retired" && status.state !== "retiring") {
          if (target.stopping) await release(target);
          else if (
            status.remaining_ms <= profile.limits.temporary_lease_ms / 2 &&
            status.maximum_remaining_ms > profile.limits.temporary_lease_ms / 2
          )
            await adapter.renewTemporary(session, status.lease_id);
        }
        if (!disposed && current.current === target) {
          target.message = null;
          render();
        }
      } catch {
        if (!disposed && current.current === target) {
          target.message = "Microphone status unavailable. Checking again.";
          render();
        }
      } finally {
        pending = false;
      }
    }
    const timer = window.setInterval(
      () => void poll(),
      profile.limits.min_refresh_interval_ms,
    );
    return () => {
      disposed = true;
      window.clearInterval(timer);
    };
  }, [active, adapter, release, session]);

  const section = useSettingsNavigation()?.section;
  useEffect(() => {
    const target = current.current;
    if (
      target &&
      target.status?.state !== "retired" &&
      section &&
      section !== "Audio & speech"
    ) {
      target.stopping = true;
      void release(target);
      render();
    }
  }, [section, release]);

  async function start() {
    const entry = choices?.entries.find(
      (row) => row.id === selection && row.availability === "available",
    );
    if (active || !supported || !choices || !entry) return;
    const target: Attempt = {
      request: crypto.randomUUID(),
      input: { id: entry.id, generation: choices.generation },
      label: `${entry.label} (${choices.entries.indexOf(entry) + 1})${entry.is_default ? " · Default" : ""}`,
      lease: null,
      status: null,
      stopping: false,
      releasing: false,
      releaseAttempted: false,
      message: null,
    };
    current.current = target;
    setNotice(null);
    render();
    try {
      const lease = await adapter.acquireTemporary(
        session,
        { kind: "capture_test", parameters: { input: target.input } },
        target.request,
      );
      if (!mounted.current || current.current !== target) return;
      if (
        lease.kind !== "capture_test" ||
        lease.acquire_request_id !== target.request ||
        (target.lease && target.lease !== lease.lease_id)
      )
        throw new Error("Microphone response mismatch");
      target.lease = lease.lease_id;
      if (target.stopping) await release(target);
    } catch (error) {
      if (!mounted.current || current.current !== target) return;
      const reason = code(error);
      if (
        !target.lease &&
        reason &&
        [
          "unsupported",
          "invalid_request",
          "busy",
          "unavailable",
          "stale_revision",
          "shutting_down",
          "cleanup_unconfirmed",
        ].includes(reason)
      ) {
        current.current = null;
        setNotice(
          `Microphone test rejected (${reason}). Refresh inputs before retrying.`,
        );
        setChoices(null);
        setSelection("");
      } else {
        target.message =
          "Start response unavailable. Checking status. Close and reopen Settings to retry.";
      }
    } finally {
      if (mounted.current) render();
    }
  }

  const result = attempt?.status?.result;
  const levels =
    result &&
    "rms" in result &&
    attempt?.status?.state === "running" &&
    attempt.status.outcome === "pending" &&
    !attempt.stopping &&
    !attempt.message
      ? result
      : null;
  return (
    <section aria-label="Microphone test">
      <h4>Microphone test</h4>
      <p>
        Measures the selected Integration input until Stop or lease expiry. No
        recording or speech recognition. Saved devices are selected separately.
      </p>
      {choices && !supported && (
        <p>Isolated microphone testing is unavailable on this Integration.</p>
      )}
      <label>
        Test microphone{" "}
        <select
          aria-label="Test microphone"
          value={selection}
          disabled={active || !supported}
          onChange={(event) => setSelection(event.target.value)}
        >
          <option value="">Select an input</option>
          {choices?.entries.map((entry, index) => (
            <option
              key={entry.id}
              value={entry.id}
              disabled={entry.availability !== "available"}
            >
              {entry.label} ({index + 1}){entry.is_default ? " · Default" : ""}
              {entry.availability !== "available"
                ? ` · ${entry.availability.replace(/_/g, " ")}`
                : ""}
            </option>
          ))}
        </select>
      </label>
      <button
        type="button"
        disabled={active}
        onClick={() => {
          setNotice(null);
          setRefreshChoices((n) => n + 1);
        }}
      >
        Refresh microphone inputs
      </button>
      <button
        type="button"
        disabled={active || !supported || !selection}
        onClick={() => void start()}
      >
        Start microphone test
      </button>
      {active && (
        <button
          type="button"
          disabled={attempt.releasing}
          onClick={() => {
            attempt.stopping = true;
            attempt.releaseAttempted = false;
            void release(attempt);
            render();
          }}
        >
          Stop microphone test
        </button>
      )}
      {choices?.admission_health === "cleanup_unconfirmed" && (
        <p role="alert">Temporary resource cleanup is unconfirmed.</p>
      )}
      {notice && <p role="status">{notice}</p>}
      {attempt && (
        <>
          <p role="status">
            {attempt.label}: {describe(attempt)}
          </p>
          {attempt.status?.cleanup && (
            <p role="status">
              {attempt.status.cleanup === "unconfirmed"
                ? "Microphone cleanup is unconfirmed."
                : `Microphone cleanup ${attempt.status.cleanup}.`}
            </p>
          )}
        </>
      )}
      {levels && (
        <div>
          <meter
            aria-label="Microphone level"
            min={0}
            max={1}
            value={levels.rms}
          />
          <span>
            {" "}
            RMS {(levels.rms * 100).toFixed(1)}% · Peak{" "}
            {(levels.peak * 100).toFixed(1)}%
          </span>
        </div>
      )}
    </section>
  );
}
