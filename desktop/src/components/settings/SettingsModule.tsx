import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import type { ConfigurationCommit } from "../../contracts/ConfigurationCommit";
import type { ConfigurationDocument } from "../../contracts/ConfigurationDocument";
import type { ConfigurationResource } from "../../contracts/ConfigurationResource";
import type { CredentialStatus } from "../../contracts/CredentialStatus";
import type { PttTxSlot } from "../../contracts/PttTxSlot";
import type { SettingsChoice } from "../../contracts/SettingsChoice";
import type { SettingsRead } from "../../contracts/SettingsRead";
import type { XaiSettings } from "../../contracts/XaiSettings";
import type {
  AudioChoiceCategory,
  SettingsHostAdapter,
  SettingsOperations,
} from "../../core/settingsHost";
import { AircraftPttView, validBindings } from "./AircraftPttView";
import { parseVolume, type RawVolumes, volumeDraft } from "./AudioVolumes";
import { FieldEditor, type Json, parseOptionalNumber } from "./FieldEditor";
import { GamepadBinding } from "./GamepadBinding";
import { MicrophoneTest } from "./MicrophoneTest";
import {
  buttonDraft,
  parseButton,
  type RawButtons,
  validButtons,
} from "./PttFields";
import {
  applicationFieldLabel,
  RuntimeSettingsView,
} from "./RuntimeSettingsView";
import { SamplePlayback } from "./SamplePlayback";
import {
  ProviderSaveUnchanged,
  useSettingsNavigation,
} from "./SettingsNavigation";
import { VrDraftPreview } from "./VrDraftPreview";
import { vrDraftErrors } from "./vrDraftErrors";

type HostOperations = SettingsOperations | SettingsHostAdapter;

function hasTemporaryActions(
  adapter: HostOperations,
): adapter is SettingsHostAdapter {
  return "sessionId" in adapter;
}

const sections: { title: string; resource: ConfigurationResource }[] = [
  { title: "Runtime settings", resource: { resource: "runtime_settings" } },
  {
    title: "Aircraft PTT bindings",
    resource: { resource: "aircraft_bindings", resource_key: "F-14" },
  },
  { title: "Environment", resource: { resource: "runtime_environment" } },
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

function sameValue(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (!a || !b || typeof a !== "object" || typeof b !== "object") return false;
  if (Array.isArray(a) || Array.isArray(b))
    return (
      Array.isArray(a) &&
      Array.isArray(b) &&
      a.length === b.length &&
      a.every((value, index) => sameValue(value, b[index]))
    );
  const left = a as Record<string, unknown>;
  const right = b as Record<string, unknown>;
  const keys = Object.keys(left);
  const rightKeys = Object.keys(right);
  return (
    keys.length === rightKeys.length &&
    keys.every(
      (key) => rightKeys.includes(key) && sameValue(left[key], right[key]),
    )
  );
}

// Settings documents contain plain records, scalar fields and atomic arrays.
function rebaseSetting<T>(
  base: T,
  draft: T,
  saved: T,
  conflict: () => void,
): T {
  if (sameValue(base, draft)) return saved;
  if (sameValue(base, saved) || sameValue(draft, saved)) return draft;
  if (
    base &&
    draft &&
    saved &&
    typeof base === "object" &&
    typeof draft === "object" &&
    typeof saved === "object" &&
    !Array.isArray(base) &&
    !Array.isArray(draft) &&
    !Array.isArray(saved)
  ) {
    const merged = { ...saved };
    for (const key of new Set([
      ...Object.keys(draft),
      ...Object.keys(saved),
    ]) as Set<keyof T>) {
      const value = rebaseSetting(base[key], draft[key], saved[key], conflict);
      if (value === undefined) delete merged[key];
      else merged[key] = value;
    }
    return merged;
  }
  conflict();
  return draft;
}

function changedLabels(
  before: unknown,
  after: unknown,
  path = "",
  shared = false,
): string[] {
  if (sameValue(before, after)) return [];
  const label = applicationFieldLabel(path) ?? path;
  const group = path.split(".")[0];
  const destination: Record<string, string> = {
    ptt: "Push-to-talk",
    dcs: "DCS World",
    services: "Services & startup",
    vr: "VR overlay",
    xai: "Services & startup",
  };
  const pending = shared
    ? `${destination[group] ?? "Audio & speech"} — ${label}`
    : label;
  if (path === "audio.input_device" || path === "audio.output_device")
    return [pending];
  if (Array.isArray(before) || Array.isArray(after)) return [pending];
  if (/^(ptt\.bindings|bindings)\.TX[1-4]$/.test(path)) return [pending];
  if (
    before &&
    after &&
    typeof before === "object" &&
    typeof after === "object"
  ) {
    const a = before as Record<string, unknown>;
    const b = after as Record<string, unknown>;
    return [...new Set([...Object.keys(a), ...Object.keys(b)])].flatMap((key) =>
      changedLabels(a[key], b[key], path ? `${path}.${key}` : key, shared),
    );
  }
  return [pending];
}

export function ResourceEditor({
  adapter,
  title,
  resource,
}: {
  adapter: HostOperations;
  title: string;
  resource: ConfigurationResource;
}) {
  const navigation = useSettingsNavigation();
  const section = navigation?.section;
  const ProviderControls = navigation?.ProviderControls;
  const providerVisible =
    resource.resource === "runtime_settings" && section === "AI provider";
  const [providerVisited, setProviderVisited] = useState(false);
  const [runtimeVisited, setRuntimeVisited] = useState(false);
  const [showCredential, setShowCredential] = useState(true);
  useEffect(() => {
    if (providerVisible) setProviderVisited(true);
    else if (resource.resource === "runtime_settings") setRuntimeVisited(true);
  }, [providerVisible, resource.resource]);

  const [snapshot, setSnapshot] = useState<SettingsRead | null>(null);
  const [draft, setDraft] = useState<ConfigurationDocument | null>(null);
  const latestDraft = useRef(draft);
  latestDraft.current = draft;
  const [rawOverrides, setRawOverrides] = useState<Record<string, string>>({});
  const invalidOverridePaths = Object.keys(rawOverrides).filter(
    (path) => parseOptionalNumber(rawOverrides[path]) === undefined,
  );
  const [rawVolumes, setRawVolumes] = useState<RawVolumes | undefined>();
  const [rawButtons, setRawButtons] = useState<RawButtons>({});
  const rawDraft = useRef({ rawVolumes, rawButtons, rawOverrides });
  rawDraft.current = { rawVolumes, rawButtons, rawOverrides };
  const [deviceChoices, setDeviceChoices] = useState<{
    input: SettingsChoice[];
    output: SettingsChoice[];
  }>({ input: [], output: [] });
  const [deviceEpoch, setDeviceEpoch] = useState(0);
  const deviceEpochRef = useRef(0);
  const [deviceStatus, setDeviceStatus] = useState<string | undefined>();
  const [error, setError] = useState<string | null>(null);
  const [applicationUnavailable, setApplicationUnavailable] = useState(false);
  const [result, setResult] = useState<ConfigurationCommit | null>(null);
  const [busy, setBusy] = useState(false);
  const [reloadRequired, setReloadRequired] = useState(false);
  const latestRuntime = useRef({ snapshot, busy });
  latestRuntime.current = { snapshot, busy };
  const generation = useRef(0);
  const mounted = useRef(true);
  const latestAdapter = useRef(adapter);
  latestAdapter.current = adapter;
  useEffect(() => {
    let active = true;
    setDeviceChoices({ input: [], output: [] });
    setDeviceStatus(undefined);
    if (resource.resource === "runtime_settings" && adapter.audioChoices) {
      setDeviceStatus("Reading saved devices…");
      void Promise.allSettled([
        adapter.audioChoices("audio_input"),
        adapter.audioChoices("audio_output"),
      ]).then(([input, output]) => {
        if (!active || deviceEpochRef.current !== deviceEpoch) return;
        const validInput =
          input.status === "fulfilled" &&
          input.value.category === "audio_input";
        const validOutput =
          output.status === "fulfilled" &&
          output.value.category === "audio_output";
        setDeviceChoices({
          input: validInput ? input.value.entries : [],
          output: validOutput ? output.value.entries : [],
        });
        setDeviceStatus(
          validInput && validOutput
            ? undefined
            : "Device list unavailable. Refresh to try again.",
        );
      });
    }
    return () => {
      active = false;
    };
  }, [adapter, resource, deviceEpoch]);
  const readApplication = useCallback(
    (revision: string, request: number) => {
      void (
        adapter.applicationDetail?.(resource, revision) ??
        adapter.applicationState()
      )
        .then((results) => {
          if (mounted.current && request === generation.current) {
            const matching = results.find(
              (r) =>
                sameResource(r.resource, resource) && r.revision === revision,
            );
            setResult(matching ?? null);
            setApplicationUnavailable(!matching);
          }
        })
        .catch(() => {
          if (mounted.current && request === generation.current)
            setApplicationUnavailable(true);
        });
    },
    [adapter, resource],
  );
  const load = useCallback(async () => {
    const request = ++generation.current;
    setBusy(true);
    try {
      const next = await adapter.read(resource);
      if (
        !sameResource(next.resource, resource) ||
        next.document.kind !== resource.resource ||
        !next.revision
      )
        throw new Error("Configuration source mismatch");
      if (!mounted.current || request !== generation.current) return;
      setRawOverrides({});
      setSnapshot(next);
      setDraft(next.document);
      setApplicationUnavailable(false);
      setRawButtons(
        next.document.kind === "runtime_settings"
          ? buttonDraft(next.document.value.ptt.bindings)
          : next.document.kind === "aircraft_bindings"
            ? buttonDraft(next.document.value)
            : {},
      );
      setRawVolumes(
        next.document.kind === "runtime_settings"
          ? volumeDraft(next.document.value.audio)
          : undefined,
      );
      setError(null);
      setResult(null);
      setReloadRequired(false);
      readApplication(next.revision, request);
    } catch (e) {
      if (mounted.current && request === generation.current) {
        setError(message(e));
      }
    } finally {
      if (mounted.current && request === generation.current) setBusy(false);
    }
  }, [adapter, resource, readApplication]);
  useLayoutEffect(() => {
    mounted.current = true;
    setSnapshot(null);
    setDraft(null);
    setRawOverrides({});
    setRawVolumes(undefined);
    setRawButtons({});
    setResult(null);
    setError(null);
    setApplicationUnavailable(false);
    setReloadRequired(false);
    void load();
    return () => {
      mounted.current = false;
      ++generation.current;
    };
  }, [load]);
  const savedDocument = snapshot?.document;
  const vrErrors =
    section && draft?.kind === "runtime_settings"
      ? vrDraftErrors(
          draft.value.vr,
          savedDocument?.kind === "runtime_settings"
            ? savedDocument.value.vr
            : undefined,
        )
      : [];
  const save = async () => {
    if (
      !snapshot ||
      latestRuntime.current.snapshot?.revision !== snapshot.revision ||
      !draft ||
      busy ||
      reloadRequired ||
      invalidOverridePaths.length > 0 ||
      vrErrors.some((error) => error.blocksSave) ||
      (rawVolumes &&
        Object.values(rawVolumes).some(
          (value) => parseVolume(value) === null,
        )) ||
      (draft.kind === "aircraft_bindings" &&
        (!validBindings(draft.value) ||
          !validButtons(draft.value, rawButtons))) ||
      (draft.kind === "runtime_settings" &&
        (!validBindings(draft.value.ptt.bindings) ||
          !validButtons(draft.value.ptt.bindings, rawButtons)))
    )
      return;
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
        if (draft.kind === "runtime_settings") {
          setRawOverrides({});
          setRawVolumes(volumeDraft(draft.value.audio));
          setRawButtons(buttonDraft(draft.value.ptt.bindings));
        } else if (draft.kind === "aircraft_bindings") {
          setRawButtons(buttonDraft(draft.value));
        }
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
  const pendingLabels =
    section && savedDocument && draft
      ? changedLabels(
          savedDocument.value,
          draft.value,
          resource.resource === "aircraft_bindings" ? "bindings" : "",
          resource.resource === "runtime_settings",
        )
      : [];
  const savedBindings =
    savedDocument?.kind === "runtime_settings"
      ? savedDocument.value.ptt.bindings
      : savedDocument?.kind === "aircraft_bindings"
        ? savedDocument.value
        : null;
  const dirty =
    !!draft &&
    !!savedDocument &&
    (invalidOverridePaths.length > 0 ||
      !sameValue(draft, savedDocument) ||
      (savedDocument.kind === "runtime_settings" &&
        !sameValue(rawVolumes, volumeDraft(savedDocument.value.audio))) ||
      (savedBindings !== null &&
        Object.entries(savedBindings).some(
          ([slot, binding]) =>
            rawButtons[slot as PttTxSlot] !== String(binding.button_code),
        )));
  const changeButton = (slot: PttTxSlot, raw: string) => {
    setRawButtons((current) => ({ ...current, [slot]: raw }));
    setDraft((current) => {
      if (
        !current ||
        (current.kind !== "runtime_settings" &&
          current.kind !== "aircraft_bindings")
      )
        return current;
      const bindings =
        current.kind === "runtime_settings"
          ? current.value.ptt.bindings
          : current.value;
      const binding = bindings[slot];
      if (!binding) return current;
      const parsed = parseButton(raw);
      const next = {
        ...bindings,
        [slot]: {
          ...binding,
          ...(parsed === null ? {} : { button_code: parsed }),
        },
      };
      return current.kind === "runtime_settings"
        ? {
            ...current,
            value: {
              ...current.value,
              ptt: { ...current.value.ptt, bindings: next },
            },
          }
        : { ...current, value: next };
    });
  };
  async function saveProviderFields(xai: XaiSettings) {
    if (
      !snapshot ||
      snapshot.document.kind !== "runtime_settings" ||
      busy ||
      reloadRequired
    )
      throw new ProviderSaveUnchanged("Runtime settings unavailable");
    const document = {
      kind: "runtime_settings" as const,
      value: { ...snapshot.document.value, xai },
    };
    const request = ++generation.current;
    setBusy(true);
    try {
      const commit = await adapter.update({
        resource,
        expected_revision: snapshot.revision,
        document,
      });
      if (
        commit.status === "rejected" &&
        sameResource(commit.resource, resource)
      )
        throw new ProviderSaveUnchanged("Provider settings were not changed");
      if (
        commit.status !== "committed" ||
        !commit.revision ||
        !sameResource(commit.resource, resource)
      )
        throw new Error("Provider settings save unconfirmed");
      const savedRevision = commit.fields.some((field) =>
        field.key.startsWith("xai."),
      )
        ? commit.revision
        : null;
      if (
        !mounted.current ||
        latestAdapter.current !== adapter ||
        request !== generation.current
      )
        return savedRevision;
      setSnapshot({
        ...snapshot,
        revision: commit.revision,
        document,
        defaults: false,
      });
      setDraft((current) =>
        current?.kind === "runtime_settings"
          ? { ...current, value: { ...current.value, xai } }
          : current,
      );
      setResult(commit);
      return savedRevision;
    } finally {
      if (request === generation.current && mounted.current) setBusy(false);
    }
  }
  async function readProviderRuntime() {
    const before = latestRuntime.current;
    if (before.busy || before.snapshot?.document.kind !== "runtime_settings")
      throw new Error("Runtime settings unavailable");
    const request = generation.current;
    const observed = await adapter.read(resource);
    if (
      !mounted.current ||
      latestAdapter.current !== adapter ||
      request !== generation.current ||
      latestRuntime.current.snapshot?.revision !== before.snapshot.revision ||
      !sameResource(observed.resource, resource) ||
      observed.document.kind !== "runtime_settings"
    )
      throw new Error("Runtime settings unavailable");
    if (observed.revision === before.snapshot.revision)
      readApplication(observed.revision, request);
    return adoptProviderRuntime(before.snapshot, observed);
  }
  function adoptProviderRuntime(
    previous: SettingsRead,
    observed: SettingsRead,
  ) {
    if (
      previous.document.kind !== "runtime_settings" ||
      observed.document.kind !== "runtime_settings"
    )
      throw new Error("Runtime settings unavailable");
    if (previous.revision !== observed.revision) {
      // A late application query and its Retry action belong to the superseded revision.
      const request = ++generation.current;
      setResult(null);
      setApplicationUnavailable(false);
      readApplication(observed.revision, request);
    }
    const local = latestDraft.current;
    if (local?.kind !== "runtime_settings")
      throw new Error("Runtime draft unavailable");
    const base = previous.document.value;
    const saved = observed.document.value;
    let conflict = false;
    const onConflict = () => {
      conflict = true;
    };
    // Incomplete numeric text has no typed value for the three-way merge.
    for (const field of Object.keys(
      base.vr.style_overrides,
    ) as (keyof typeof base.vr.style_overrides)[]) {
      const raw = rawDraft.current.rawOverrides[`vr.style_overrides.${field}`];
      if (
        raw !== undefined &&
        parseOptionalNumber(raw) === undefined &&
        base.vr.style_overrides[field] !== saved.vr.style_overrides[field]
      ) {
        onConflict();
      }
    }
    const merged = rebaseSetting(base, local.value, saved, onConflict);
    const volumes = rebaseSetting(
      volumeDraft(base.audio),
      rawDraft.current.rawVolumes ?? volumeDraft(base.audio),
      volumeDraft(saved.audio),
      onConflict,
    );
    const buttons = rebaseSetting(
      buttonDraft(base.ptt.bindings),
      rawDraft.current.rawButtons,
      buttonDraft(saved.ptt.bindings),
      onConflict,
    );
    latestRuntime.current = { snapshot: observed, busy: false };
    setSnapshot(observed);
    setDraft({ kind: "runtime_settings", value: merged });
    setRawVolumes(volumes);
    setRawButtons(buttons);
    if (conflict) {
      setReloadRequired(true);
      setError(
        "Saved Runtime settings overlap your draft. Review and reload before saving.",
      );
      throw new Error("Runtime settings conflict");
    }
    return {
      revision: observed.revision,
      xai: observed.document.value.xai,
    };
  }
  const providerPanel = ProviderControls &&
    (providerVisible || providerVisited) && (
      <div hidden={!providerVisible}>
        {snapshot?.document.kind === "runtime_settings" && (
          <ProviderControls
            key={hasTemporaryActions(adapter) ? adapter.sessionId : "local"}
            reloadRequired={reloadRequired}
            readRuntime={readProviderRuntime}
            xai={snapshot.document.value.xai}
            saveXai={saveProviderFields}
            onCredentialVisibility={setShowCredential}
          />
        )}
        {(!snapshot || reloadRequired) && (
          <div role="status">
            Runtime preferences unavailable. Reloading replaces the shared
            draft.
            <button type="button" disabled={busy} onClick={() => void load()}>
              Reload runtime settings
            </button>
          </div>
        )}
        <div hidden={!!snapshot && !reloadRequired && !showCredential}>
          <LegacyCredential adapter={adapter} provider />
        </div>
      </div>
    );
  if (resource.resource === "runtime_settings") {
    const previewDisabled =
      busy ||
      reloadRequired ||
      invalidOverridePaths.length > 0 ||
      vrErrors.length > 0;
    const runtimePanel = (
      <RuntimeSettingsView
        title={title}
        available={snapshot !== null}
        defaults={snapshot?.defaults ?? null}
        baseline={
          savedDocument?.kind === "runtime_settings"
            ? savedDocument.value
            : undefined
        }
        draft={draft?.kind === "runtime_settings" ? draft.value : null}
        error={error}
        applicationUnavailable={applicationUnavailable}
        result={result}
        busy={busy}
        reloadRequired={reloadRequired}
        dirty={dirty}
        pendingLabels={pendingLabels}
        onReload={() => void load()}
        onSave={() => void save()}
        onChange={(next) => setDraft({ kind: "runtime_settings", value: next })}
        vrErrors={vrErrors}
        invalidOverridePaths={invalidOverridePaths}
        optionalNumbers={{
          raw: rawOverrides,
          edit: (path, text) =>
            setRawOverrides((current) => {
              const next = { ...current };
              if (text === undefined) delete next[path];
              else next[path] = text;
              return next;
            }),
        }}
        rawVolumes={rawVolumes}
        rawButtons={rawButtons}
        onButtonChange={changeButton}
        microphoneAction={
          hasTemporaryActions(adapter) ? (
            <MicrophoneTest key={adapter.sessionId} adapter={adapter} />
          ) : (
            <>
              <p>
                Isolated microphone testing is unavailable on this Integration.
              </p>
              <button type="button" disabled>
                Capture test
              </button>
            </>
          )
        }
        sampleAction={
          hasTemporaryActions(adapter) ? (
            <SamplePlayback
              key={`sample:${adapter.sessionId}`}
              adapter={adapter}
            />
          ) : (
            <>
              <p>Sample playback is unavailable on this Integration.</p>
              <button type="button" disabled>
                Play sample
              </button>
            </>
          )
        }
        inputChoices={deviceChoices.input}
        outputChoices={deviceChoices.output}
        deviceStatus={deviceStatus}
        deviceChoicesCurrent={() =>
          deviceEpochRef.current === deviceEpoch &&
          latestAdapter.current === adapter
        }
        onRefreshDevices={
          adapter.audioChoices
            ? () => {
                deviceEpochRef.current += 1;
                setDeviceChoices({ input: [], output: [] });
                setDeviceEpoch(deviceEpochRef.current);
              }
            : undefined
        }
        onVolumeChange={(field, raw) => {
          setRawVolumes((current) =>
            current ? { ...current, [field]: raw } : current,
          );
          setDraft((current) => {
            if (current?.kind !== "runtime_settings") return current;
            const value = parseVolume(raw);
            return {
              ...current,
              value: {
                ...current.value,
                audio: {
                  ...current.value.audio,
                  ...(value === null ? {} : { [field]: value }),
                },
              },
            };
          });
        }}
        temporaryActions={
          hasTemporaryActions(adapter) ? (
            <>
              <VrDraftPreview
                key={adapter.sessionId}
                adapter={adapter}
                settings={
                  draft?.kind === "runtime_settings" ? draft.value.vr : null
                }
                disabled={previewDisabled}
              />
              <VrDraftPreview
                key={`${adapter.sessionId}-headset`}
                kind="vr_headset_demo"
                adapter={adapter}
                settings={
                  draft?.kind === "runtime_settings" ? draft.value.vr : null
                }
                disabled={previewDisabled}
              />
            </>
          ) : null
        }
      />
    );
    return (
      <>
        {providerPanel}
        {(!providerVisible || runtimeVisited) && (
          <div hidden={providerVisible}>{runtimePanel}</div>
        )}
      </>
    );
  }
  const value = draft?.value as Json | undefined;
  return (
    <section
      className="panel"
      aria-label={title}
      tabIndex={-1}
      id={
        resource.resource === "aircraft_bindings" ? "settings-ptt" : undefined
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
      {draft?.kind === "aircraft_bindings" &&
      resource.resource === "aircraft_bindings" ? (
        <>
          <p>{dirty ? "Unsaved changes." : "No unsaved changes."}</p>
          <AircraftPttView
            aircraft={resource.resource_key}
            value={draft.value}
            disabled={busy || reloadRequired}
            rawButtons={rawButtons}
            onButtonChange={changeButton}
            onChange={(next) =>
              setDraft({ kind: "aircraft_bindings", value: next })
            }
          />
        </>
      ) : (
        draft &&
        value !== undefined && (
          <FieldEditor
            value={value}
            path={draft.kind === "aircraft_bindings" ? "bindings" : ""}
            disabled={busy || reloadRequired}
            onChange={(next) =>
              setDraft({ ...draft, value: next } as ConfigurationDocument)
            }
          />
        )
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
            if (latestDraft.current !== draft) return;
            setRawButtons((current) => ({
              ...current,
              [slot]: String(binding.button_code),
            }));
            setDraft((current) =>
              current === draft && current?.kind === "aircraft_bindings"
                ? { ...current, value: { ...current.value, [slot]: binding } }
                : current,
            );
          }}
        />
      )}
      {section && (
        <p role="status">
          {pendingLabels.length
            ? `Save will commit to ${resource.resource === "aircraft_bindings" ? resource.resource_key : title}: ${pendingLabels.join(", ")}.`
            : `No pending ${title.toLowerCase()} changes.`}
        </p>
      )}
      <button
        type="button"
        disabled={
          busy ||
          !snapshot ||
          !draft ||
          reloadRequired ||
          (draft.kind === "aircraft_bindings" &&
            (!validBindings(draft.value) ||
              !validButtons(draft.value, rawButtons)))
        }
        onClick={() => void save()}
      >
        Save {title}
      </button>
      {result?.status === "committed" && (
        <div role="status">
          <p>Saved. {result.application.replace(/_/g, " ")}</p>
          <p>Saved revision: {result.revision}</p>
          {result.fields.map((field) => (
            <p key={field.key}>
              {applicationFieldLabel(field.key) && (
                <>
                  <span>{applicationFieldLabel(field.key)}</span>
                  {" — "}
                </>
              )}
              <span>
                {field.key}: {field.application.replace(/_/g, " ")}
              </span>
            </p>
          ))}
          {resource.resource === "aircraft_bindings" &&
            (result.application === "not_applicable" ||
              result.fields.some(
                (field) => field.application === "not_applicable",
              )) && (
              <p>
                Some application outcomes are not applicable to the current
                aircraft context.
              </p>
            )}
          {resource.resource === "aircraft_bindings" &&
            !dirty &&
            (result.application === "apply_failed" ||
              result.fields.some(
                (field) => field.application === "apply_failed",
              )) && (
              <button
                type="button"
                disabled={busy || reloadRequired}
                onClick={() => void save()}
              >
                Retry application
              </button>
            )}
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

function LegacyCredential({
  adapter,
  provider = false,
}: {
  adapter: SettingsOperations;
  provider?: boolean;
}) {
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
      if (!next.available || next.key !== "xai.api-key" || !next.revision)
        throw new Error("Credential status unavailable");
      if (current === generation.current) {
        setStatus(next);
        setError(null);
        setValue("");
      }
    } catch {
      if (current === generation.current) {
        setStatus(null);
        setError("Credential status could not be read.");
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
      aria-label={provider ? "Grok credentials" : "Legacy runtime credential"}
      id="settings-rio"
    >
      <h3>{provider ? "Grok API key" : "Legacy runtime credential"}</h3>
      <p>
        {provider
          ? "Stored by this Integration."
          : "Rio native provider credentials remain managed by Rio."}
      </p>
      <p>
        {provider
          ? status?.available
            ? status.configured
              ? "Stored"
              : "Absent"
            : error
              ? "Read failed"
              : "Loading…"
          : status?.configured
            ? "Configured"
            : "Not configured or unavailable"}
      </p>
      {error && <p role="alert">{error}</p>}
      <input
        aria-label={
          provider ? "New Grok API key" : "New legacy runtime credential"
        }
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
        {provider ? "Save Grok API key" : "Replace credential"}
      </button>
      <button
        type="button"
        disabled={!status || busy || (provider && !status.configured)}
        onClick={() => void change(true)}
      >
        {provider ? "Remove Grok API key" : "Remove credential"}
      </button>
      <button type="button" disabled={busy} onClick={() => void load()}>
        {provider ? "Retry credential status" : "Reload credential status"}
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
  const navigation = useSettingsNavigation();
  const section = navigation?.section;
  const root = useRef<HTMLDivElement>(null);
  function jump(target: string) {
    const block = root.current?.querySelector<HTMLElement>(
      `#settings-${target}`,
    );
    // When the runtime draft is unavailable its status explains why global PTT is missing.
    const destination =
      block ?? root.current?.querySelector<HTMLElement>("#settings-audio");
    destination?.focus({ preventScroll: true });
    destination?.scrollIntoView({ block: "start" });
  }
  return (
    <div className="settings-module" ref={root}>
      <h2>{section ?? "Settings"}</h2>
      {!section && (
        <nav className="settings-shortcuts" aria-label="Settings shortcuts">
          {[
            ["Audio devices", "audio"],
            ["Microphone test", "microphone-test"],
            ["Sample playback", "playback"],
            ["Global PTT", "global-ptt"],
            ["Aircraft PTT", "ptt"],
          ].map(([label, target]) => (
            <button type="button" key={target} onClick={() => jump(target)}>
              {label}
            </button>
          ))}
        </nav>
      )}
      <p>
        Saving configuration and applying it to the runtime are separate
        operations.
      </p>
      {sections.map((item) => {
        const editor = (
          <ResourceEditor key={item.title} adapter={adapter} {...item} />
        );
        if (!section) return editor;
        if (item.resource.resource === "runtime_environment")
          return (
            <details key={item.title} hidden={section !== "Services & startup"}>
              <summary>Advanced</summary>
              {editor}
            </details>
          );
        return (
          <div
            key={item.title}
            hidden={
              item.resource.resource === "aircraft_bindings" &&
              section !== "Push-to-talk"
            }
          >
            {editor}
          </div>
        );
      })}
      {section ? (
        <div hidden={section !== "Services & startup"}>
          {!navigation?.ProviderControls && (
            <LegacyCredential adapter={adapter} />
          )}
        </div>
      ) : (
        <LegacyCredential adapter={adapter} />
      )}
      {(!section || section === "Audio & speech") && adapter.audioChoices && (
        <IntegrationAudioChoices read={adapter.audioChoices} />
      )}
      {!hasTemporaryActions(adapter) && (
        <section className="panel">
          <h3>Temporary settings actions</h3>
          <p>
            Actions become available when Integration supports the resource.
          </p>
          {["Listen for binding", "Open desktop preview"]
            .filter(
              (label) =>
                !section ||
                section ===
                  (label === "Open desktop preview"
                    ? "VR overlay"
                    : "Push-to-talk"),
            )
            .map((label) => (
              <button key={label} type="button" disabled>
                {label}
              </button>
            ))}
        </section>
      )}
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
