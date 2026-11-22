import { useCallback, useEffect, useRef, useState } from "react";
import profile from "../../../../contracts/integration-admin-profile.json";
import type { LeaseStatus } from "../../contracts/LeaseStatus";
import type { PttBindingConfig } from "../../contracts/PttBindingConfig";
import type { PttTxSlot } from "../../contracts/PttTxSlot";
import type { SettingsChoices } from "../../contracts/SettingsChoices";
import { CommandError } from "../../core/invoke";
import type { SettingsHostAdapter } from "../../core/settingsHost";

import { useSettingsNavigation } from "./SettingsNavigation";

const slots: PttTxSlot[] = ["TX1", "TX2", "TX3", "TX4"];
const limits = profile.limits;

type Candidate = { slot: PttTxSlot; binding: PttBindingConfig };

type Attempt = {
  adapter: SettingsHostAdapter;
  draft: object;
  aircraft: string;
  slot: PttTxSlot;
  revision: string;
  controllerLabel: string;
  selectionId: string;
  draftId: string;
  acquireId: string;
  leaseId: string | null;
  cancelled: boolean;
  released: boolean;
};

function controllerLabels(entries: SettingsChoices["entries"]): string[] {
  const totals = new Map<string, number>();
  for (const { label } of entries) {
    totals.set(label, (totals.get(label) ?? 0) + 1);
  }
  const seen = new Map<string, number>();
  return entries.map(({ label }) => {
    const count = totals.get(label) ?? 1;
    if (count === 1) return label;
    const ordinal = (seen.get(label) ?? 0) + 1;
    seen.set(label, ordinal);
    return `${label} (${ordinal} of ${count})`;
  });
}

function actionId() {
  return Array.from(crypto.getRandomValues(new Uint32Array(4)), (word) =>
    word.toString(16).padStart(8, "0"),
  ).join("-");
}

function waitForNextRead() {
  return new Promise<void>((resolve) => {
    setTimeout(resolve, limits.min_refresh_interval_ms);
  });
}

function readCandidate(
  attempt: Attempt,
  status: LeaseStatus,
): Candidate | null {
  const result = status.result;
  if (
    status.outcome !== "succeeded" ||
    !result ||
    !("candidate" in result) ||
    result.draft_id !== attempt.draftId ||
    result.aircraft_key !== attempt.aircraft ||
    result.slot !== attempt.slot ||
    result.expected_revision !== attempt.revision
  )
    return null;
  const { button, display_name } = result.candidate;
  return { slot: result.slot, binding: { ...button, display_name } };
}

function rejectionText(error: unknown): string | null {
  if (!(error instanceof CommandError)) return null;
  const code = typeof error.raw === "string" ? error.raw : error.code;
  switch (code) {
    case "busy":
      return "Controller capture is already in use.";
    case "cleanup_unconfirmed":
      return "Controller listener cleanup is unconfirmed.";
    case "stale_revision":
      return "Controller choices changed. Refresh controllers.";
    case "unsupported":
      return "This Integration does not support controller capture.";
    case "invalid_request":
      return "Integration rejected the controller selection.";
    default:
      return null;
  }
}

function statusText(status: LeaseStatus) {
  if (status.state === "retiring") return "Removing controller listener…";
  if (status.state === "starting") return "Starting controller listener…";
  if (status.state === "running") return "Listening for a controller button…";
  switch (status.reason) {
    case "expired":
      return "No binding captured.";
    case "device_unavailable":
      return "The selected controller became unavailable.";
    case "native_failed":
      return "The controller listener failed.";
    default:
      return status.outcome === "succeeded"
        ? "Binding captured. Review and accept it into the draft."
        : "Binding capture cancelled.";
  }
}

export function GamepadBinding({
  adapter,
  aircraft,
  draft,
  revision,
  disabled,
  accept,
}: {
  adapter: SettingsHostAdapter;
  aircraft: string;
  draft: object | null;
  revision: string | undefined;
  disabled: boolean;
  accept: (candidate: Candidate) => void;
}) {
  const [choices, setChoices] = useState<SettingsChoices | null>(null);
  const [cleanupUnconfirmed, setCleanupUnconfirmed] = useState(false);
  const [attemptCleanup, setAttemptCleanup] = useState<
    LeaseStatus["cleanup"] | null
  >(null);
  const [selected, setSelected] = useState("");
  const [slot, setSlot] = useState<PttTxSlot>("TX1");
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState(false);
  const [candidate, setCandidate] = useState<{
    attempt: Attempt;
    value: Candidate;
  } | null>(null);
  const active = useRef<Attempt | null>(null);
  const current = useRef({ adapter, draft, revision, aircraft });
  current.current = { adapter, draft, revision, aircraft };
  const view = useRef(0);
  const refreshVersion = useRef(0);

  const refresh = useCallback(async () => {
    const request = ++refreshVersion.current;
    const [gamepad, capabilities] = await Promise.allSettled([
      adapter.settingsChoices(adapter.sessionId, "gamepad"),
      adapter.settingsChoices(adapter.sessionId, "capabilities"),
    ]);
    if (
      request !== refreshVersion.current ||
      current.current.adapter !== adapter
    )
      return;
    const response = gamepad.status === "fulfilled" ? gamepad.value : null;
    setChoices(response);
    setCleanupUnconfirmed(
      response?.admission_health === "cleanup_unconfirmed" ||
        (capabilities.status === "fulfilled" &&
          capabilities.value.admission_health === "cleanup_unconfirmed"),
    );
    setSelected((previous) =>
      response?.entries.some(
        (entry) => entry.id === previous && entry.availability === "available",
      )
        ? previous
        : "",
    );
  }, [adapter]);

  useEffect(() => {
    ++view.current;
    setChoices(null);
    setSelected("");
    void refresh();
    return () => {
      ++view.current;
      ++refreshVersion.current;
      if (active.current) active.current.cancelled = true;
    };
  }, [refresh]);

  const section = useSettingsNavigation()?.section;
  useEffect(() => {
    if (section && section !== "Push-to-talk") {
      // Keep polling by acquisition ID until a lost admission can be released.
      if (active.current) active.current.cancelled = true;
      setCandidate(null);
    }
  }, [section]);

  function matches(attempt: Attempt) {
    const latest = current.current;
    return (
      latest.adapter === attempt.adapter &&
      latest.draft === attempt.draft &&
      latest.revision === attempt.revision &&
      latest.aircraft === attempt.aircraft
    );
  }

  async function listen() {
    const choice = choices?.entries.find(
      (entry) => entry.id === selected && entry.availability === "available",
    );
    if (
      active.current ||
      !choices ||
      !choice ||
      !draft ||
      !revision ||
      disabled
    )
      return;
    const generation = view.current;
    const present = () => view.current === generation;
    const attempt: Attempt = {
      adapter,
      draft,
      revision,
      aircraft,
      slot,
      controllerLabel: choice.label,
      selectionId: choice.id,
      draftId: actionId(),
      acquireId: actionId(),
      leaseId: null,
      cancelled: false,
      released: false,
    };
    active.current = attempt;
    setCandidate(null);
    setAttemptCleanup(null);
    setBusy(true);
    setMessage("Requesting controller listener…");
    try {
      try {
        const reply = await adapter.acquireTemporary(
          adapter.sessionId,
          {
            kind: "binding_listen",
            parameters: {
              gamepad: { id: choice.id, generation: choices.generation },
              aircraft_key: aircraft,
              slot,
              draft_id: attempt.draftId,
              expected_revision: revision,
            },
          },
          attempt.acquireId,
        );
        if (
          reply.acquire_request_id === attempt.acquireId &&
          reply.kind === "binding_listen"
        )
          attempt.leaseId = reply.lease_id;
      } catch (error) {
        const rejection = rejectionText(error);
        if (rejection) {
          if (present()) setMessage(rejection);
          return;
        }
        // A reply can be lost after admission. Reconcile by acquisition ID.
      }

      const unknownUntil = performance.now() + limits.request_timeout_ms;
      const observeUntil =
        performance.now() +
        limits.temporary_lease_ms +
        limits.cleanup_timeout_ms;
      while (true) {
        if (!present() || !matches(attempt)) attempt.cancelled = true;
        if (attempt.cancelled && attempt.leaseId && !attempt.released) {
          try {
            await adapter.releaseTemporary(adapter.sessionId, attempt.leaseId);
            attempt.released = true;
          } catch {
            // The same lease can still be released after a transient reply loss.
          }
        }
        if (!present()) return;

        let status: LeaseStatus | undefined;
        try {
          const response = await adapter.readTemporary(adapter.sessionId, null);
          status = response.leases.find(
            (entry) =>
              entry.kind === "binding_listen" &&
              entry.acquire_request_id === attempt.acquireId &&
              (!attempt.leaseId || entry.lease_id === attempt.leaseId),
          );
        } catch {
          // A bounded status retry can reconcile a transient read error.
        }
        if (!present()) {
          if (!attempt.released && status) {
            void adapter
              .releaseTemporary(adapter.sessionId, status.lease_id)
              .catch(() => {});
          }
          return;
        }
        if (!matches(attempt)) attempt.cancelled = true;
        if (status) {
          attempt.leaseId = status.lease_id;
          setAttemptCleanup(status.cleanup);
          setMessage(
            attempt.cancelled &&
              status.outcome === "succeeded" &&
              status.state === "retired"
              ? "Binding capture cancelled."
              : statusText(status),
          );
          if (status.state === "retired") {
            const value = readCandidate(attempt, status);
            if (value && !attempt.cancelled && matches(attempt))
              setCandidate({ attempt, value });
            return;
          }
        } else if (
          performance.now() >= (attempt.leaseId ? observeUntil : unknownUntil)
        ) {
          setMessage(
            "Controller listener status is unavailable. Refresh controller choices before retrying.",
          );
          setChoices(null);
          return;
        }
        await waitForNextRead();
      }
    } finally {
      if (active.current === attempt) active.current = null;
      if (present()) setBusy(false);
    }
  }

  const visibleCandidate =
    candidate &&
    matches(candidate.attempt) &&
    candidate.attempt.selectionId === selected &&
    candidate.attempt.slot === slot
      ? candidate
      : null;
  const entries = choices?.entries ?? [];
  const labels = controllerLabels(entries);
  const hasAvailableController = entries.some(
    (entry) => entry.availability === "available",
  );
  return (
    <fieldset>
      <legend>Capture a PTT binding</legend>
      <p>
        Press a button on the selected controller. Its current flight action can
        still run.
      </p>
      <label>
        Controller
        <select
          value={selected}
          disabled={busy}
          onChange={(event) => setSelected(event.target.value)}
        >
          <option value="">Select a controller</option>
          {entries.map((entry, index) => (
            <option
              key={entry.id}
              value={entry.id}
              disabled={entry.availability !== "available"}
            >
              {labels[index]}
              {entry.availability === "available" ? "" : " (unavailable)"}
            </option>
          ))}
        </select>
      </label>
      <label>
        PTT slot
        <select
          value={slot}
          disabled={busy}
          onChange={(event) => setSlot(event.target.value as PttTxSlot)}
        >
          {slots.map((value) => (
            <option key={value}>{value}</option>
          ))}
        </select>
      </label>
      {!busy && !hasAvailableController && (
        <p>No available controller choices.</p>
      )}
      {cleanupUnconfirmed && (
        <p role="alert">
          Integration reports incomplete temporary settings cleanup.
        </p>
      )}
      <button type="button" disabled={busy} onClick={() => void refresh()}>
        Refresh controllers
      </button>
      <button
        type="button"
        disabled={
          busy ||
          disabled ||
          !selected ||
          !draft ||
          !revision ||
          !choices?.supported_kinds.includes("binding_listen")
        }
        onClick={() => void listen()}
      >
        Listen for binding
      </button>
      {busy && (
        <button
          type="button"
          onClick={() => {
            if (active.current) active.current.cancelled = true;
            setMessage("Cancelling controller listener…");
          }}
        >
          Cancel binding capture
        </button>
      )}
      {message && <p role="status">{message}</p>}
      {attemptCleanup && (
        <p role="status">
          {attemptCleanup === "unconfirmed"
            ? "Controller listener cleanup is unconfirmed."
            : `Controller listener cleanup ${attemptCleanup}.`}
        </p>
      )}
      {visibleCandidate && (
        <>
          <p>
            {visibleCandidate.attempt.controllerLabel},{" "}
            {visibleCandidate.value.binding.display_name} for{" "}
            {visibleCandidate.attempt.aircraft} {visibleCandidate.value.slot}
          </p>
          <button
            type="button"
            disabled={disabled}
            onClick={() => {
              if (!matches(visibleCandidate.attempt)) return;
              accept(visibleCandidate.value);
              setCandidate(null);
              setMessage(
                `Added ${visibleCandidate.attempt.controllerLabel}, ${visibleCandidate.value.binding.display_name} to the ${visibleCandidate.attempt.aircraft} ${visibleCandidate.value.slot} draft.`,
              );
            }}
          >
            Accept binding
          </button>
          <button
            type="button"
            onClick={() => {
              setCandidate(null);
              setMessage("Binding dismissed.");
            }}
          >
            Dismiss binding
          </button>
        </>
      )}
    </fieldset>
  );
}
