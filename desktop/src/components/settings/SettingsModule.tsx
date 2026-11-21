import { useCallback, useEffect, useId, useRef, useState } from "react";
import type { ConfigurationCommit } from "../../contracts/ConfigurationCommit";
import type { ConfigurationDocument } from "../../contracts/ConfigurationDocument";
import type { ConfigurationResource } from "../../contracts/ConfigurationResource";
import type { CredentialStatus } from "../../contracts/CredentialStatus";
import type { SettingsChoice } from "../../contracts/SettingsChoice";
import type { SettingsRead } from "../../contracts/SettingsRead";
import type {
  AudioChoiceCategory,
  SettingsHostAdapter,
  SettingsOperations,
} from "../../core/settingsHost";
import { GamepadBinding } from "./GamepadBinding";
import { MicrophoneTest } from "./MicrophoneTest";
import { SamplePlayback } from "./SamplePlayback";
import { VrDraftPreview } from "./VrDraftPreview";

type HostOperations = SettingsOperations | SettingsHostAdapter;

function hasTemporaryActions(
  adapter: HostOperations,
): adapter is SettingsHostAdapter {
  return "sessionId" in adapter;
}

type Json = string | number | boolean | null | Json[] | { [key: string]: Json };
const sections: { title: string; resource: ConfigurationResource }[] = [
  { title: "Runtime settings", resource: { resource: "runtime_settings" } },
  { title: "Environment", resource: { resource: "runtime_environment" } },
  {
    title: "Aircraft PTT bindings",
    resource: { resource: "aircraft_bindings", resource_key: "F-14" },
  },
];

function sameResource(
  a: ConfigurationResource,
  b: ConfigurationResource,
): boolean {
  return (
    a.resource === b.resource &&
    (a.resource !== "aircraft_bindings" ||
      (b.resource === "aircraft_bindings" && a.resource_key === b.resource_key))
  );
}

function message(error: unknown): string {
  if (typeof error === "object" && error !== null && "code" in error)
    return String(error.code);
  return error instanceof Error ? error.message : String(error);
}

function FieldEditor({
  value,
  path,
  onChange,
  disabled,
}: {
  value: Json;
  path: string;
  onChange: (value: Json) => void;
  disabled: boolean;
}) {
  const id = useId();
  // A cleared numeric draft is null; its mounted field remains numeric.
  const numeric = useRef(
    typeof value === "number" ||
      (value === null &&
        path.includes("style_overrides.") &&
        !path.endsWith("_color")),
  ).current;
  // These rendered DTO fields are String, while other text fields are nullable.
  // Use the owning type's nullability even when an optional value is populated.
  const nullableText =
    !/(?:^|\.)bindings\.TX[1-4]\.(?:device_name|display_name)$/.test(path) &&
    ![
      "xai.reasoning_effort",
      "vr.theme_preset",
      "vr.accessibility.font_size_preset",
      "vr.subtitle.anchor",
      "vr.comms_card.anchor",
      "vr.checklist.anchor",
    ].includes(path);
  if (
    path.endsWith("bindings") &&
    value !== null &&
    typeof value === "object" &&
    !Array.isArray(value)
  ) {
    return (
      <fieldset disabled={disabled}>
        <legend>{path}</legend>
        {["TX1", "TX2", "TX3", "TX4"].map((slot) => (
          <div key={slot}>
            <label>
              {slot}
              <input
                aria-label={`${path}.${slot}.enabled`}
                type="checkbox"
                checked={slot in value}
                onChange={(e) => {
                  const next = { ...value };
                  if (e.target.checked)
                    next[slot] = {
                      device_uuid: null,
                      device_name: "",
                      button_code: 0,
                      display_name: "",
                    };
                  else delete next[slot];
                  onChange(next);
                }}
              />
            </label>
            {value[slot] && (
              <FieldEditor
                value={value[slot]}
                path={`${path}.${slot}`}
                disabled={disabled}
                onChange={(next) => onChange({ ...value, [slot]: next })}
              />
            )}
          </div>
        ))}
      </fieldset>
    );
  }
  if (value !== null && typeof value === "object" && !Array.isArray(value)) {
    return (
      <fieldset disabled={disabled}>
        <legend>{path || "Values"}</legend>
        {Object.entries(value)
          .filter(
            ([key]) =>
              !["version", "settings_folder", "_kiki_configuration"].includes(
                key,
              ),
          )
          .map(([key, child]) => (
            <FieldEditor
              key={key}
              value={child}
              path={path ? `${path}.${key}` : key}
              disabled={disabled}
              onChange={(next) => onChange({ ...value, [key]: next })}
            />
          ))}
      </fieldset>
    );
  }
  // Arrays (DND phases) retain their typed members; no JSON editor or implicit coercion.
  if (Array.isArray(value))
    return (
      <fieldset disabled={disabled}>
        <legend>{path}</legend>
        {[
          "Startup",
          "Taxi",
          "Takeoff",
          "Enroute",
          "Bfm",
          "Refuel",
          "Approach",
          "Landing",
          "Shutdown",
        ].map((phase) => (
          <label key={phase}>
            {phase}
            <input
              type="checkbox"
              aria-label={`${path}.${phase}`}
              checked={value.includes(phase)}
              onChange={(e) =>
                onChange(
                  e.target.checked
                    ? [...value, phase]
                    : value.filter((v) => v !== phase),
                )
              }
            />
          </label>
        ))}
      </fieldset>
    );
  return (
    <label
      htmlFor={id}
      style={{ display: "flex", gap: "1rem", margin: "0.5rem 0" }}
    >
      <span>{path}</span>
      {typeof value === "boolean" ? (
        <input
          id={id}
          aria-label={path}
          type="checkbox"
          checked={value}
          disabled={disabled}
          onChange={(e) => onChange(e.target.checked)}
        />
      ) : (
        <input
          id={id}
          aria-label={path}
          type={numeric ? "number" : "text"}
          step="any"
          value={value ?? ""}
          disabled={disabled}
          onChange={(e) =>
            onChange(
              numeric
                ? e.target.value === ""
                  ? null
                  : Number(e.target.value)
                : e.target.value === "" && nullableText
                  ? null
                  : e.target.value,
            )
          }
        />
      )}
    </label>
  );
}

function ResourceEditor({
  adapter,
  title,
  resource,
}: {
  adapter: HostOperations;
  title: string;
  resource: ConfigurationResource;
}) {
  const [snapshot, setSnapshot] = useState<SettingsRead | null>(null);
  const [draft, setDraft] = useState<ConfigurationDocument | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [applicationUnavailable, setApplicationUnavailable] = useState(false);
  const [result, setResult] = useState<ConfigurationCommit | null>(null);
  const [busy, setBusy] = useState(false);
  const [reloadRequired, setReloadRequired] = useState(false);
  const generation = useRef(0);
  const mounted = useRef(true);
  const latestAdapter = useRef(adapter);
  latestAdapter.current = adapter;
  const load = useCallback(async () => {
    const request = ++generation.current;
    setBusy(true);
    setApplicationUnavailable(false);
    try {
      const next = await adapter.read(resource);
      if (
        !sameResource(next.resource, resource) ||
        next.document.kind !== resource.resource ||
        !next.revision
      )
        throw new Error("Configuration source mismatch");
      if (!mounted.current || request !== generation.current) return;
      setSnapshot(next);
      setDraft(next.document);
      setError(null);
      setResult(null);
      setReloadRequired(false);
      void (
        adapter.applicationDetail?.(resource, next.revision) ??
        adapter.applicationState()
      )
        .then((results) => {
          if (mounted.current && request === generation.current)
            setResult(
              results.find(
                (r) =>
                  sameResource(r.resource, resource) &&
                  r.revision === next.revision,
              ) ?? null,
            );
        })
        .catch(() => {
          if (mounted.current && request === generation.current)
            setApplicationUnavailable(true);
        });
    } catch (e) {
      if (mounted.current && request === generation.current) {
        setError(message(e));
        setSnapshot(null);
        setDraft(null);
      }
    } finally {
      if (mounted.current && request === generation.current) setBusy(false);
    }
  }, [adapter, resource]);
  useEffect(() => {
    mounted.current = true;
    void load();
    return () => {
      mounted.current = false;
      ++generation.current;
    };
  }, [load]);
  const save = async () => {
    if (!snapshot || !draft || busy || reloadRequired) return;
    // Retire reads started before this mutation, including application queries.
    const request = ++generation.current;
    setBusy(true);
    setError(null);
    setResult(null);
    setApplicationUnavailable(false);
    const source = adapter;
    try {
      const next = await source.update({
        resource,
        expected_revision: snapshot.revision,
        document: draft,
      });
      if (
        !mounted.current ||
        request !== generation.current ||
        latestAdapter.current !== source
      )
        return;
      if (
        !sameResource(next.resource, resource) ||
        (next.status === "committed" && !next.revision)
      )
        throw new Error("Configuration result mismatch");
      setResult(next);
      if (next.status !== "committed") {
        setError(next.error?.code ?? "Save rejected");
        setReloadRequired(next.error?.code === "stale_revision");
      } else if (next.revision) {
        setSnapshot({
          ...snapshot,
          revision: next.revision,
          document: draft,
          defaults: false,
        });
        if (!next.fields.length) {
          void (
            source.applicationDetail?.(resource, next.revision) ??
            source.applicationState()
          )
            .then((details) => {
              if (
                mounted.current &&
                request === generation.current &&
                latestAdapter.current === source
              ) {
                const detail = details.find(
                  (entry) =>
                    sameResource(entry.resource, resource) &&
                    entry.revision === next.revision,
                );
                if (detail) {
                  setResult({
                    ...next,
                    application: detail.application,
                    fields: detail.fields,
                  });
                } else {
                  setApplicationUnavailable(true);
                }
              }
            })
            .catch(() => {
              if (
                mounted.current &&
                request === generation.current &&
                latestAdapter.current === source
              )
                setApplicationUnavailable(true);
            });
        }
      }
    } catch {
      if (mounted.current && request === generation.current) {
        setError(
          "Save outcome unknown. Reload to reconcile before explicitly resubmitting.",
        );
        setReloadRequired(true);
      }
    } finally {
      if (mounted.current && request === generation.current) setBusy(false);
    }
  };
  const value = draft?.value as Json | undefined;
  return (
    <section
      className="panel"
      aria-label={title}
      id={
        resource.resource === "runtime_settings"
          ? "settings-audio"
          : resource.resource === "aircraft_bindings"
            ? "settings-ptt"
            : undefined
      }
    >
      <h3>{title}</h3>
      {snapshot?.defaults === true && (
        <p>Defaults — no saved configuration exists yet.</p>
      )}
      {error && <p role="alert">{error}</p>}
      {applicationUnavailable && (
        <p role="alert">
          Application details unavailable. Reload to check again.
        </p>
      )}
      {!snapshot && (
        <p>Configuration unavailable. Dependent actions are disabled.</p>
      )}
      <button type="button" disabled={busy} onClick={() => void load()}>
        Reload {title}
      </button>
      {draft && value !== undefined && (
        <FieldEditor
          value={value}
          path={draft.kind === "aircraft_bindings" ? "bindings" : ""}
          disabled={busy || reloadRequired}
          onChange={(next) =>
            setDraft({ ...draft, value: next } as ConfigurationDocument)
          }
        />
      )}
      {resource.resource === "aircraft_bindings" && "sessionId" in adapter && (
        <GamepadBinding
          key={adapter.sessionId}
          adapter={adapter}
          aircraft={resource.resource_key}
          draft={draft}
          revision={snapshot?.revision}
          disabled={busy || reloadRequired}
          accept={({ slot, binding }) => {
            setDraft((current) =>
              current === draft && current?.kind === "aircraft_bindings"
                ? { ...current, value: { ...current.value, [slot]: binding } }
                : current,
            );
          }}
        />
      )}
      {resource.resource === "runtime_settings" &&
        hasTemporaryActions(adapter) && (
          <>
            <VrDraftPreview
              key={adapter.sessionId}
              adapter={adapter}
              settings={
                draft?.kind === "runtime_settings" ? draft.value.vr : null
              }
              disabled={busy || reloadRequired}
            />
            <VrDraftPreview
              key={`${adapter.sessionId}-headset`}
              kind="vr_headset_demo"
              adapter={adapter}
              settings={
                draft?.kind === "runtime_settings" ? draft.value.vr : null
              }
              disabled={busy || reloadRequired}
            />
          </>
        )}
      <button
        type="button"
        disabled={busy || !snapshot || !draft || reloadRequired}
        onClick={() => void save()}
      >
        Save {title}
      </button>
      {result?.status === "committed" && (
        <div role="status">
          <p>Saved. {result.application.replace(/_/g, " ")}</p>
          {result.fields.map((field) => (
            <p key={field.key}>
              {field.key}: {field.application.replace(/_/g, " ")}
            </p>
          ))}
        </div>
      )}
      {reloadRequired && (
        <p>
          Your draft is retained. Reload explicitly, review the latest values,
          then resubmit.
        </p>
      )}
    </section>
  );
}

function LegacyCredential({ adapter }: { adapter: SettingsOperations }) {
  const [status, setStatus] = useState<CredentialStatus | null>(null);
  const [value, setValue] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<ConfigurationCommit | null>(null);
  const [busy, setBusy] = useState(false);
  const generation = useRef(0);
  const load = useCallback(async () => {
    const current = ++generation.current;
    try {
      const next = await adapter.credentialStatus("xai.api-key");
      if (current === generation.current) {
        setStatus(next);
        setError(null);
        setValue("");
      }
    } catch (e) {
      if (current === generation.current) {
        setStatus(null);
        setError(message(e));
      }
    }
  }, [adapter]);
  useEffect(() => {
    setBusy(false);
    setStatus(null);
    setValue("");
    setResult(null);
    void load();
    return () => {
      ++generation.current;
    };
  }, [load]);
  const change = async (remove: boolean) => {
    if (!status || busy) return;
    setBusy(true);
    const current = generation.current;
    try {
      const next = remove
        ? await adapter.removeCredential(status.key, status.revision)
        : await adapter.replaceCredential(status.key, status.revision, value);
      if (current !== generation.current) return;
      setResult(next);
      setValue("");
      if (next.status === "committed") {
        await load();
      } else {
        setError(next.error?.code ?? "Credential change rejected");
        setStatus(null);
      }
    } catch {
      if (current === generation.current) {
        setStatus(null);
        setValue("");
        setError("Credential outcome unknown; reload before retrying.");
      }
    } finally {
      if (current === generation.current || current + 1 === generation.current)
        setBusy(false);
    }
  };
  return (
    <section
      className="panel"
      aria-label="Legacy runtime credential"
      id="settings-rio"
    >
      <h3>Legacy runtime credential</h3>
      <p>Rio native provider credentials remain managed by Rio.</p>
      <p>
        {status?.configured ? "Configured" : "Not configured or unavailable"}
      </p>
      {error && <p role="alert">{error}</p>}
      <input
        aria-label="New legacy runtime credential"
        autoComplete="off"
        type="password"
        disabled={!status || busy}
        value={value}
        onChange={(e) => setValue(e.target.value)}
      />
      <button
        type="button"
        disabled={!status || !value || busy}
        onClick={() => void change(false)}
      >
        Replace credential
      </button>
      <button
        type="button"
        disabled={!status || busy}
        onClick={() => void change(true)}
      >
        Remove credential
      </button>
      <button type="button" disabled={busy} onClick={() => void load()}>
        Reload credential status
      </button>
      {result?.status === "committed" && (
        <p role="status">Credential saved; restart required.</p>
      )}
    </section>
  );
}

type AudioChoiceState =
  | { status: "loading" }
  | { status: "failed"; error: string }
  | { status: "ready"; entries: SettingsChoice[] };

const choiceStatus: Record<SettingsChoice["availability"], string> = {
  available: "",
  unavailable: "Unavailable",
  busy: "In use",
  cleanup_unconfirmed: "Cleanup unconfirmed",
};

function AudioDevices({
  title,
  category,
  read,
}: {
  title: string;
  category: AudioChoiceCategory;
  read: NonNullable<SettingsOperations["audioChoices"]>;
}) {
  const [choices, setChoices] = useState<AudioChoiceState>({
    status: "loading",
  });
  useEffect(() => {
    let current = true;
    setChoices({ status: "loading" });
    void read(category).then(
      (reply) => {
        if (current) setChoices({ status: "ready", entries: reply.entries });
      },
      (error: unknown) => {
        if (current) setChoices({ status: "failed", error: message(error) });
      },
    );
    return () => {
      current = false;
    };
  }, [category, read]);

  const entries = choices.status === "ready" ? choices.entries : [];
  const labelCounts = new Map<string, number>();
  for (const entry of entries) {
    labelCounts.set(entry.label, (labelCounts.get(entry.label) ?? 0) + 1);
  }
  const labelOccurrences = new Map<string, number>();

  return (
    <section aria-label={title}>
      <h4>{title}</h4>
      {choices.status === "loading" && <p role="status">Reading devices…</p>}
      {choices.status === "failed" && (
        <p role="status">
          {choices.error === "unsupported"
            ? "Audio discovery is unsupported by this Integration."
            : "Device list unavailable."}
        </p>
      )}
      {choices.status === "ready" &&
        (entries.length === 0 ? (
          <p role="status">No devices found.</p>
        ) : (
          <ul>
            {entries.map((entry) => {
              const occurrence = (labelOccurrences.get(entry.label) ?? 0) + 1;
              labelOccurrences.set(entry.label, occurrence);
              return (
                <li key={entry.id}>
                  {entry.label}
                  {(labelCounts.get(entry.label) ?? 0) > 1 &&
                    ` (${occurrence})`}
                  {entry.is_default && " · Default"}
                  {choiceStatus[entry.availability] &&
                    ` · ${choiceStatus[entry.availability]}`}
                </li>
              );
            })}
          </ul>
        ))}
    </section>
  );
}

function IntegrationAudioChoices({
  read,
}: {
  read: NonNullable<SettingsOperations["audioChoices"]>;
}) {
  const [revision, setRevision] = useState(0);
  return (
    <section className="panel">
      <h3>Integration audio devices</h3>
      <AudioDevices
        key={`inputs-${revision}`}
        title="Inputs"
        category="audio_input"
        read={read}
      />
      <AudioDevices
        key={`outputs-${revision}`}
        title="Outputs"
        category="audio_output"
        read={read}
      />
      <button type="button" onClick={() => setRevision((value) => value + 1)}>
        Refresh audio devices
      </button>
    </section>
  );
}

/** Both hosts render this implementation. Native effects are adapter capabilities. */
export function SettingsModule({ adapter }: { adapter: HostOperations }) {
  return (
    <div className="settings-module">
      <h2>Settings</h2>
      <p>
        Saving configuration and applying it to the runtime are separate
        operations.
      </p>
      {sections.map((section) => (
        <ResourceEditor key={section.title} adapter={adapter} {...section} />
      ))}
      <LegacyCredential adapter={adapter} />
      {adapter.audioChoices && (
        <IntegrationAudioChoices read={adapter.audioChoices} />
      )}
      <section className="panel" id="settings-microphone-test">
        <h3>Temporary settings actions</h3>
        <p>Actions become available when Integration supports the resource.</p>
        {hasTemporaryActions(adapter) && (
          <MicrophoneTest key={adapter.sessionId} adapter={adapter} />
        )}
        {[
          ...(!hasTemporaryActions(adapter) ? ["Capture test"] : []),
          ...(!hasTemporaryActions(adapter) ? ["Listen for binding"] : []),
          ...(!hasTemporaryActions(adapter) ? ["Play sample"] : []),
          ...(!hasTemporaryActions(adapter) ? ["VR preview"] : []),
        ].map((label) => (
          <button key={label} type="button" disabled>
            {label}
          </button>
        ))}
        {hasTemporaryActions(adapter) && (
          <SamplePlayback
            key={`sample:${adapter.sessionId}`}
            adapter={adapter}
          />
        )}
      </section>
    </div>
  );
}

export function IntegrationSettingsHost({
  adapter,
}: {
  adapter: HostOperations;
}) {
  return <SettingsModule adapter={adapter} />;
}
export function FrontendSettingsHost({ adapter }: { adapter: HostOperations }) {
  return <SettingsModule adapter={adapter} />;
}
