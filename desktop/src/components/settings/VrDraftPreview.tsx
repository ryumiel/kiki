import { useCallback, useEffect, useReducer, useRef, useState } from "react";
import profile from "../../../../contracts/integration-admin-profile.json";
import type { LeaseStatus } from "../../contracts/LeaseStatus";
import type { SettingsChoices } from "../../contracts/SettingsChoices";
import type { VrSettingsCompat } from "../../contracts/VrSettingsCompat";
import type { SettingsHostAdapter } from "../../core/settingsHost";
import { useSettingsNavigation } from "./SettingsNavigation";

const { min_refresh_interval_ms, temporary_lease_ms } = profile.limits;

type Attempt = {
  requestId: string;
  draftId: string;
  leaseId: string | null;
  status: LeaseStatus | null;
  previous: Attempt | null;
  acquiring: boolean;
  cancelling: boolean;
  releaseState: "idle" | "sent" | "failed";
  message: string | null;
};

function code(error: unknown): string | undefined {
  if (typeof error !== "object" || error === null || !("code" in error))
    return undefined;
  return String(error.code);
}

function blocksPreview(attempt: Attempt | null): boolean {
  return (
    attempt !== null &&
    attempt.status?.state !== "retired" &&
    (attempt.acquiring ||
      attempt.cancelling ||
      !attempt.leaseId ||
      attempt.status?.state === "retiring")
  );
}

function describe(attempt: Attempt, headset: boolean): string {
  const status = attempt.status;
  if (status?.cleanup === "unconfirmed")
    return "Preview cleanup is unconfirmed.";
  if (status?.outcome === "failed")
    return status.reason === "device_unavailable"
      ? "Preview renderer is unavailable."
      : "Preview renderer failed.";
  if (status?.state === "retired") return "Preview closed.";
  if (attempt.message) return attempt.message;
  if (attempt.cancelling || status?.state === "retiring")
    return "Closing preview…";
  if (
    headset &&
    attempt.status?.state === "running" &&
    attempt.status.result &&
    "published" in attempt.status.result &&
    attempt.status.result.draft_id === attempt.draftId &&
    attempt.status.result.published
  )
    return "Demo published to the headset overlay. Check its appearance in the headset or VR View.";
  if (
    status?.state === "running" &&
    status.result &&
    "rendered" in status.result &&
    status.result.draft_id === attempt.draftId &&
    status.result.rendered
  )
    return "Preview is open on Integration.";
  return "Opening preview…";
}

export function VrDraftPreview({
  adapter,
  settings,
  disabled,
  kind = "vr_preview",
}: {
  adapter: SettingsHostAdapter;
  settings: VrSettingsCompat | null;
  disabled: boolean;
  kind?: "vr_preview" | "vr_headset_demo";
}) {
  const headset = kind === "vr_headset_demo";
  const session = adapter.sessionId;
  const current = useRef<Attempt | null>(null);
  const mounted = useRef(false);
  const [capabilities, setCapabilities] = useState<SettingsChoices | null>(
    null,
  );
  const [unavailable, setUnavailable] = useState(false);
  const supported = capabilities?.supported_kinds.includes(kind) ?? false;
  const [active, setActive] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [, refresh] = useReducer((version: number) => version + 1, 0);
  const attempt = current.current;

  useEffect(() => {
    mounted.current = true;
    let valid = true;
    let retry: number | undefined;
    let watchingRetirement = true;
    async function readCapabilities() {
      try {
        const choices = await adapter.settingsChoices(session, "capabilities");
        if (!valid) return;
        setCapabilities(choices);
        setUnavailable(false);
        // A successor can open while the predecessor is still retiring.
        // Observe only coarse health until Integration confirms availability.
        watchingRetirement =
          choices.supported_kinds.includes(kind) &&
          choices.admission_health !== "available";
      } catch {
        if (valid) setUnavailable(true);
      }
      if (valid && watchingRetirement) {
        retry = window.setTimeout(
          () => void readCapabilities(),
          min_refresh_interval_ms,
        );
      }
    }
    void readCapabilities();
    return () => {
      valid = false;
      window.clearTimeout(retry);
      mounted.current = false;
      current.current = null;
      // Native Settings retirement also fences pending acquisitions.
    };
  }, [adapter, session, kind]);

  const release = useCallback(
    async (target: Attempt) => {
      if (!target.leaseId || target.releaseState === "sent") return;
      target.releaseState = "sent";
      try {
        await adapter.releaseTemporary(session, target.leaseId);
      } catch {
        if (current.current === target) {
          target.releaseState = "failed";
          target.message =
            "Cancel response unavailable. Checking preview status.";
          refresh();
        }
      }
    },
    [adapter, session],
  );

  useEffect(() => {
    if (!active) return;
    let pending = false;
    let disposed = false;
    async function poll() {
      const target = current.current;
      if (pending || !target) return;
      pending = true;
      try {
        const snapshot = await adapter.readTemporary(session, null);
        if (disposed || current.current !== target) return;
        const statuses = snapshot.leases.filter((item) => item.kind === kind);
        const status = statuses.find(
          (item) => item.acquire_request_id === target.requestId,
        );
        if (target.previous) {
          target.previous.status =
            statuses.find(
              (item) => item.acquire_request_id === target.previous?.requestId,
            ) ?? target.previous.status;
          if (!status && target.previous.status?.cleanup === "unconfirmed")
            target.message = "Previous preview cleanup is unconfirmed.";
        }
        if (!status || (target.leaseId && status.lease_id !== target.leaseId)) {
          refresh();
          return;
        }

        target.leaseId = status.lease_id;
        target.previous = null;
        target.status = status;
        if (!target.cancelling) target.message = null;
        if (status.state === "retired") {
          setActive(false);
        } else if (
          target.cancelling &&
          target.releaseState === "idle" &&
          status.state !== "retiring"
        ) {
          await release(target);
        } else if (
          !target.cancelling &&
          status.state !== "retiring" &&
          status.remaining_ms <= temporary_lease_ms / 2 &&
          status.maximum_remaining_ms > temporary_lease_ms / 2
        ) {
          await adapter.renewTemporary(session, status.lease_id);
        }
        if (!disposed && current.current === target) refresh();
      } catch {
        if (disposed || current.current !== target) return;
        target.message = "Preview status unavailable. Checking again.";
        refresh();
      } finally {
        pending = false;
      }
    }
    const timer = window.setInterval(
      () => void poll(),
      min_refresh_interval_ms,
    );
    return () => {
      disposed = true;
      window.clearInterval(timer);
    };
  }, [active, adapter, release, session, kind]);

  async function preview() {
    const previous = current.current;
    if (disabled || !settings || !supported || blocksPreview(previous)) return;
    const target: Attempt = {
      requestId: crypto.randomUUID(),
      draftId: crypto.randomUUID(),
      leaseId: null,
      status: null,
      previous: previous?.status?.state === "retired" ? null : previous,
      acquiring: true,
      cancelling: false,
      releaseState: "idle",
      message: null,
    };
    current.current = target;
    setActive(true);
    refresh();
    try {
      const lease = await adapter.acquireTemporary(
        session,
        {
          kind,
          parameters: { draft_id: target.draftId, settings },
        },
        target.requestId,
      );
      if (current.current !== target) return;
      if (lease.kind !== kind || lease.acquire_request_id !== target.requestId)
        throw new Error("Preview response mismatch");
      target.leaseId = lease.lease_id;
      target.previous = null;
      if (target.cancelling) await release(target);
    } catch (error) {
      if (current.current !== target) return;
      const reason = code(error);
      if (
        !target.leaseId &&
        (reason === "unsupported" ||
          reason === "invalid_request" ||
          reason === "busy" ||
          reason === "unavailable" ||
          reason === "shutting_down" ||
          reason === "cleanup_unconfirmed")
      ) {
        setNotice(`Preview request rejected (${reason}).`);
        const fallback = target.previous;
        if (fallback) {
          current.current = fallback;
          if (target.cancelling) {
            fallback.cancelling = true;
            await release(fallback);
          }
        } else {
          current.current = null;
          setActive(false);
        }
      } else if (!target.leaseId) {
        target.message =
          "Preview response unavailable. Checking status. Close and reopen Settings to retry.";
      }
    } finally {
      target.acquiring = false;
      if (mounted.current) refresh();
    }
  }

  const section = useSettingsNavigation()?.section;
  useEffect(() => {
    const target = current.current;
    if (
      target &&
      target.status?.state !== "retired" &&
      section &&
      section !== "VR overlay"
    ) {
      target.cancelling = true;
      void release(target);
      refresh();
    }
  }, [section, release]);

  function cancel() {
    const target = current.current;
    if (!target) return;
    target.cancelling = true;
    target.message =
      !target.leaseId && !target.acquiring
        ? "Checking for the preview to cancel it. Close Settings to retire the session."
        : null;
    void release(target);
    refresh();
  }

  return (
    <div>
      <button
        type="button"
        disabled={disabled || !settings || !supported || blocksPreview(attempt)}
        onClick={() => {
          setNotice(null);
          void preview();
        }}
      >
        {headset ? "Show demo in headset" : "Open desktop preview"}
      </button>
      {active && (
        <button
          type="button"
          disabled={
            attempt?.cancelling &&
            (attempt.releaseState !== "failed" || !attempt.leaseId)
          }
          onClick={cancel}
        >
          {headset ? "Cancel headset demo" : "Cancel preview"}
        </button>
      )}
      {(unavailable || (capabilities && !supported)) && (
        <p>
          {headset
            ? "Headset demo is unavailable."
            : "Isolated VR preview is unavailable."}
        </p>
      )}
      {capabilities?.admission_health === "cleanup_unconfirmed" && (
        <p role="alert">Temporary resource cleanup is unconfirmed.</p>
      )}
      {supported && !headset && (
        <p>
          Opens the current unsaved draft in a temporary window on Integration.
          Cancel the preview or close the window to remove it. The window shows
          sample widgets and layout. It does not show flight timing, stacking
          limits, suppression, earcons, border color, or accessibility settings.
        </p>
      )}
      {supported && headset && (
        <p>
          Shows built-in sample widgets using this unsaved draft on the current
          headset overlay. Ordinary overlays and saved settings stay in place.
          Keep the applied cylinder radius; save and restart Integration first
          to change it. A disabled overlay, occupied placement or full atlas can
          make the demo unavailable. Cancel or close Settings to remove it.
        </p>
      )}
      {notice && <p role="status">{notice}</p>}
      {attempt && <p role="status">{describe(attempt, headset)}</p>}
    </div>
  );
}
