import { useCallback, useEffect, useReducer, useRef, useState } from "react";
import profile from "../../../../contracts/integration-admin-profile.json";
import type { LeaseStatus } from "../../contracts/LeaseStatus";
import type { SettingsChoice } from "../../contracts/SettingsChoice";
import type { SettingsChoices } from "../../contracts/SettingsChoices";
import type { SettingsHostAdapter } from "../../core/settingsHost";
import { useSettingsNavigation } from "./SettingsNavigation";

const { min_refresh_interval_ms, temporary_lease_ms } = profile.limits;
type Attempt = {
  request: string;
  output: string;
  sample: string;
  outputLabel: string;
  sampleLabel: string;
  lease: string | null;
  status: LeaseStatus | null;
  cancelling: boolean;
  release: "idle" | "sent" | "failed";
  mismatch: boolean;
  message: string | null;
};

function outputLabel(entries: SettingsChoice[], entry: SettingsChoice) {
  const duplicate =
    entries.filter((other) => other.label === entry.label).length > 1;
  return `${entry.label}${duplicate ? ` (${entries.indexOf(entry) + 1})` : ""}${entry.is_default ? " · Default" : ""}`;
}

function errorCode(error: unknown) {
  return typeof error === "object" && error !== null && "code" in error
    ? String(error.code)
    : null;
}

function describe(attempt: Attempt) {
  const status = attempt.status;
  if (status?.outcome === "failed")
    return "Sample playback failed or the selected output became unavailable.";
  if (attempt.mismatch)
    return "Sample result did not match the selected sample and output.";
  if (status?.outcome === "succeeded") return "Sample played.";
  if (status?.state === "retired") return "Sample cancelled.";
  if (attempt.message) return attempt.message;
  if (attempt.cancelling || status?.state === "retiring")
    return "Stopping sample…";
  return status?.state === "running" ? "Playing sample…" : "Starting sample…";
}

export function SamplePlayback({ adapter }: { adapter: SettingsHostAdapter }) {
  const [revision, setRevision] = useState(0);
  return (
    <>
      <p role="status">
        {revision > 0
          ? `Choices refreshed (${revision}). Choose an output and a sample again.`
          : ""}
      </p>
      <PlaybackControls
        key={`${adapter.sessionId}-${revision}`}
        adapter={adapter}
        onRefresh={() => setRevision((value) => value + 1)}
      />
    </>
  );
}

function PlaybackControls({
  adapter,
  onRefresh,
}: {
  adapter: SettingsHostAdapter;
  onRefresh: () => void;
}) {
  const session = adapter.sessionId;
  const current = useRef<Attempt | null>(null);
  const [catalog, setCatalog] = useState<{
    outputs: SettingsChoices;
    samples: SettingsChoices;
    capabilities: SettingsChoices;
  } | null>(null);
  const [output, setOutput] = useState("");
  const [sample, setSample] = useState("");
  const [loading, setLoading] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [active, setActive] = useState(false);
  const [, refresh] = useReducer((value: number) => value + 1, 0);

  useEffect(() => {
    let valid = true;
    setLoading(true);
    setCatalog(null);
    setOutput("");
    setSample("");
    void Promise.all([
      adapter.settingsChoices(session, "audio_output"),
      adapter.settingsChoices(session, "voice_sample"),
      adapter.settingsChoices(session, "capabilities"),
    ]).then(
      ([outputs, samples, capabilities]) => {
        if (valid) {
          setCatalog({ outputs, samples, capabilities });
          setLoading(false);
        }
      },
      () => {
        if (valid) {
          setNotice("Sample choices are unavailable.");
          setLoading(false);
        }
      },
    );
    return () => {
      valid = false;
    };
  }, [adapter, session]);

  useEffect(
    () => () => {
      current.current = null;
    },
    [],
  );

  const release = useCallback(
    async (target: Attempt) => {
      if (!target.lease || target.release === "sent") return;
      target.release = "sent";
      try {
        await adapter.releaseTemporary(session, target.lease);
      } catch {
        if (current.current === target) {
          target.release = "failed";
          target.message =
            "Cancel response unavailable. Checking sample status.";
          refresh();
        }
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
        const snapshot = await adapter.readTemporary(session, null);
        if (disposed || current.current !== target) return;
        const status = snapshot.leases.find(
          (item) =>
            item.kind === "sample_playback" &&
            item.acquire_request_id === target.request,
        );
        if (!status || (target.lease && target.lease !== status.lease_id))
          return;
        target.lease = status.lease_id;
        target.status = status;
        if (status.outcome === "succeeded") {
          const result = status.result;
          target.mismatch =
            !result ||
            !("sample_id" in result) ||
            result.sample_id !== target.sample ||
            result.output_id !== target.output;
        }
        if (!target.cancelling) target.message = null;
        if (status.state === "retired") setActive(false);
        else if (
          target.cancelling &&
          target.release === "idle" &&
          status.state !== "retiring"
        )
          await release(target);
        else if (
          !target.cancelling &&
          (status.state === "starting" || status.state === "running") &&
          status.remaining_ms <= temporary_lease_ms / 2 &&
          status.maximum_remaining_ms > temporary_lease_ms / 2
        ) {
          await adapter.renewTemporary(session, status.lease_id);
        }
        if (!disposed && current.current === target) refresh();
      } catch {
        if (!disposed && current.current === target) {
          target.message = "Sample status unavailable. Checking again.";
          refresh();
        }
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
  }, [active, adapter, release, session]);

  const supported =
    catalog?.capabilities.supported_kinds.includes("sample_playback") ?? false;
  const availableOutput = catalog?.outputs.entries.find(
    (entry) => entry.id === output && entry.availability === "available",
  );
  const availableSample = catalog?.samples.entries.find(
    (entry) => entry.id === sample && entry.availability === "available",
  );
  const quarantined =
    catalog?.capabilities.admission_health === "cleanup_unconfirmed";

  async function play() {
    if (
      active ||
      !catalog ||
      !supported ||
      !availableOutput ||
      !availableSample ||
      quarantined
    )
      return;
    const target: Attempt = {
      request: crypto.randomUUID(),
      output,
      sample,
      outputLabel: outputLabel(catalog.outputs.entries, availableOutput),
      sampleLabel: availableSample.label,
      lease: null,
      status: null,
      cancelling: false,
      release: "idle",
      mismatch: false,
      message: null,
    };
    current.current = target;
    setNotice(null);
    setActive(true);
    refresh();
    try {
      const lease = await adapter.acquireTemporary(
        session,
        {
          kind: "sample_playback",
          parameters: {
            output: {
              id: target.output,
              generation: catalog.outputs.generation,
            },
            sample: {
              id: target.sample,
              generation: catalog.samples.generation,
            },
          },
        },
        target.request,
      );
      if (current.current !== target) return;
      if (
        lease.kind !== "sample_playback" ||
        lease.acquire_request_id !== target.request
      )
        throw new Error("Sample response mismatch");
      target.lease = lease.lease_id;
      if (target.cancelling) await release(target);
    } catch (error) {
      if (current.current !== target) return;
      const code = errorCode(error);
      if (
        !target.lease &&
        code &&
        [
          "unsupported",
          "invalid_request",
          "stale_revision",
          "busy",
          "unavailable",
          "cleanup_unconfirmed",
          "shutting_down",
        ].includes(code)
      ) {
        current.current = null;
        setActive(false);
        setOutput("");
        setSample("");
        if (code === "stale_revision" || code === "unavailable")
          setCatalog(null);
        setNotice(
          `Sample request rejected (${code}). Refresh choices before retrying.`,
        );
      } else if (!target.lease) {
        target.message =
          "Sample response unavailable. Checking status; no automatic retry.";
      }
    } finally {
      if (current.current === target) refresh();
    }
  }

  const section = useSettingsNavigation()?.section;
  useEffect(() => {
    const target = current.current;
    if (
      target &&
      target.status?.state !== "retired" &&
      section &&
      section !== "Audio & speech"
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
    void release(target);
    refresh();
  }

  const attempt = current.current;
  return (
    <section aria-label="Sample playback">
      <h4>Sample playback</h4>
      <p>
        Plays the selected sample on the selected Integration output. Saved
        devices are selected separately.
      </p>
      {catalog && !supported && (
        <p>Sample playback is unavailable on this Integration.</p>
      )}
      <label>
        Sample output
        <select
          aria-label="Sample output"
          value={output}
          disabled={active || loading || !supported}
          onChange={(event) => setOutput(event.target.value)}
        >
          <option value="">Choose Integration output</option>
          {catalog?.outputs.entries.map((entry) => (
            <option
              key={entry.id}
              value={entry.id}
              disabled={entry.availability !== "available"}
            >
              {outputLabel(catalog.outputs.entries, entry)}
              {entry.availability !== "available" && ` · ${entry.availability}`}
            </option>
          ))}
        </select>
      </label>
      <label>
        Voice sample
        <select
          aria-label="Voice sample"
          value={sample}
          disabled={active || loading || !supported}
          onChange={(event) => setSample(event.target.value)}
        >
          <option value="">Choose bundled sample</option>
          {catalog?.samples.entries.map((entry) => (
            <option
              key={entry.id}
              value={entry.id}
              disabled={entry.availability !== "available"}
            >
              {entry.label}
            </option>
          ))}
        </select>
      </label>
      <button
        type="button"
        onClick={() => void play()}
        disabled={
          active ||
          loading ||
          !supported ||
          !availableOutput ||
          !availableSample ||
          quarantined
        }
      >
        Play sample
      </button>
      {active && (
        <button
          type="button"
          onClick={cancel}
          disabled={attempt?.cancelling && attempt.release === "sent"}
        >
          Cancel sample
        </button>
      )}
      <button type="button" disabled={active || loading} onClick={onRefresh}>
        Refresh sample choices
      </button>
      {loading && <p role="status">Reading sample choices…</p>}
      {quarantined && (
        <p role="alert">Temporary resource cleanup is unconfirmed.</p>
      )}
      {notice && <p role="status">{notice}</p>}
      {attempt && (
        <>
          <p role="status">
            {attempt.outputLabel} · {attempt.sampleLabel}:{" "}
            <span>
              {describe(attempt)}
              {attempt.status?.cleanup === "confirmed" && " Cleanup confirmed."}
              {attempt.status?.cleanup === "pending" && " Cleanup pending."}
            </span>
          </p>
          {attempt.status?.cleanup === "unconfirmed" && (
            <p role="status">Sample cleanup is unconfirmed.</p>
          )}
        </>
      )}
      <p>
        Audio already sent to the device may remain briefly audible after
        cancellation.
      </p>
    </section>
  );
}
