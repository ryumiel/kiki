import { useEffect, useReducer, useRef, useState } from "react";
import type { DcsPromptPair as Pair } from "../../contracts/DcsPromptPair";
import type { GeneralReply as Reply } from "../../contracts/GeneralReply";
import type { GeneralSettings as General } from "../../contracts/GeneralSettings";
import type { GeneralTarget as Target } from "../../contracts/GeneralTarget";
import type { GeneralUpdate } from "../../contracts/GeneralUpdate";
import { invokeCommand } from "../../core/invoke";

type RecordValue = Extract<Reply, { result: "ok" }>;
type Draft = {
  confirmed: RecordValue;
  base: string;
  value: General;
  dirty: boolean;
  message?: string;
  pending?: symbol;
};
// In-memory only. A window can close the settings view while a request is in flight.
const drafts = new Map<string, Draft>();
const utf8 = new TextEncoder();
function invalid(pair: Pair) {
  return [pair.user_profile, pair.ai_persona].some(
    (s) => s.includes("\0") || utf8.encode(s).length > 2048,
  );
}
function Fields({
  value,
  onChange,
}: {
  value: Pair;
  onChange: (pair: Pair) => void;
}) {
  return (
    <>
      {(["user_profile", "ai_persona"] as const).map((field) => (
        <label key={field}>
          {field === "user_profile" ? "User Profile" : "AI Persona"}
          <textarea
            value={value[field]}
            onChange={(event) =>
              onChange({ ...value, [field]: event.currentTarget.value })
            }
          />
        </label>
      ))}
      {invalid(value) && (
        <p role="alert">
          Each prompt must be 2048 UTF-8 bytes or fewer and contain no NUL
          characters.
        </p>
      )}
    </>
  );
}

function GeneralEditor({ session }: { session: string }) {
  const [, render] = useReducer((n) => n + 1, 0);
  const selected = useRef<Target | null>(null);
  const online = useRef(false);
  const sequence = useRef(0);
  const reload = useRef<() => void>(() => {});
  useEffect(() => {
    let active = true;
    let probing = false;
    let retry = true;
    async function probe(force = false) {
      if (probing) {
        retry ||= force;
        return;
      }
      probing = true;
      const target = await invokeCommand<Target | null>(
        "general_settings_target",
        { session },
      ).catch(() => null);
      probing = false;
      if (!active) return;
      const old = selected.current;
      if (!target) {
        if (old) {
          const previous = drafts.get(old.rio);
          if (previous?.pending) {
            previous.pending = undefined;
            previous.message = "Save unconfirmed. Reconnect to check Rio.";
          }
          sequence.current++;
        }
        online.current = false;
        retry = true;
        render();
        return;
      }
      const changed =
        target.connection !== old?.connection || target.rio !== old?.rio;
      if (changed && old) {
        sequence.current++;
        online.current = false;
        const previous = drafts.get(old.rio);
        if (previous?.pending) {
          previous.pending = undefined;
          previous.message = "Save unconfirmed. Check Rio before saving again.";
        }
      }
      selected.current = target;
      const draft = drafts.get(target.rio);
      if (!changed && !retry && !force) return;
      if (draft?.pending) {
        if (changed) render();
        retry = true;
        return;
      }
      retry = false;
      const ticket = ++sequence.current;
      online.current = false;
      render();
      const reply = await invokeCommand<Reply>("general_settings_request", {
        session,
        target,
      }).catch(() => null);
      if (!active || ticket !== sequence.current) return;
      if (reply?.result === "ok") {
        const current = drafts.get(target.rio);
        if (current?.dirty) current.confirmed = reply;
        else
          drafts.set(target.rio, {
            confirmed: reply,
            base: reply.revision,
            value: reply.settings,
            dirty: false,
          });
        online.current = true;
      }
      render();
    }
    const focus = () => void probe(true);
    reload.current = focus;
    focus();
    window.addEventListener("focus", focus);
    const timer = window.setInterval(() => void probe(), 1000);
    return () => {
      active = false;
      sequence.current++;
      clearInterval(timer);
      window.removeEventListener("focus", focus);
    };
  }, [session]);
  const target = selected.current;
  const draft = target && drafts.get(target.rio);
  const conflict = draft && draft.base !== draft.confirmed.revision;
  function edit(value: General) {
    if (!draft) return;
    draft.value = value;
    draft.dirty = true;
    if (!draft.pending) draft.message = undefined;
    render();
  }
  async function save() {
    if (
      !target ||
      !draft ||
      !online.current ||
      !draft.dirty ||
      conflict ||
      draft.pending ||
      invalid(draft.value)
    )
      return;
    const request = Symbol();
    const submitted = draft.value;
    draft.pending = request;
    draft.message = "Saving to Rio…";
    render();
    const reply = await invokeCommand<Reply>("general_settings_request", {
      session,
      target,
      update: {
        expected_revision: draft.base,
        settings: submitted,
      } satisfies GeneralUpdate,
    }).catch(() => null);
    if (draft.pending !== request) return;
    draft.pending = undefined;
    if (reply?.result === "ok") {
      draft.confirmed = reply;
      draft.base = reply.revision;
      draft.dirty = draft.value !== submitted;
      draft.message = draft.dirty
        ? "Rio saved the earlier edits. New edits are unsaved."
        : "Saved to Rio.";
    } else {
      draft.message =
        reply?.result === "conflict"
          ? "Rio settings changed. Compare both versions."
          : "Save unconfirmed. Check Rio before saving again.";
      if (selected.current?.connection === target.connection) {
        online.current = false;
        reload.current();
      }
    }
    render();
  }
  return (
    <fieldset>
      <legend>General Conversation</legend>
      <p>
        {target ? `Rio ${target.rio.slice(0, 12)}` : "No paired Rio connected"}
        {!online.current && target ? " · Settings unavailable" : ""}
      </p>
      <button
        type="button"
        disabled={!!draft?.pending}
        onClick={() => reload.current()}
      >
        Reload from Rio
      </button>
      {draft && (
        <>
          <Fields
            value={draft.value}
            onChange={(pair) => edit({ ...draft.value, ...pair })}
          />
          <label>
            Response Detail
            <select
              value={draft.value.response_detail}
              onChange={(e) =>
                edit({
                  ...draft.value,
                  response_detail:
                    e.currentTarget.value === "detailed" ? "detailed" : "brief",
                })
              }
            >
              <option value="brief">Brief</option>
              <option value="detailed">Detailed</option>
            </select>
          </label>
          {draft.dirty && (
            <details open={!!conflict}>
              <summary>Last confirmed Rio settings</summary>
              <p>User Profile: {draft.confirmed.settings.user_profile}</p>
              <p>AI Persona: {draft.confirmed.settings.ai_persona}</p>
              <p>Response Detail: {draft.confirmed.settings.response_detail}</p>
            </details>
          )}
          {conflict && (
            <>
              <p role="alert">Review the newer Rio settings before saving.</p>
              <button
                type="button"
                disabled={!online.current}
                onClick={() => {
                  draft.base = draft.confirmed.revision;
                  draft.message = undefined;
                  render();
                }}
              >
                Keep my edits
              </button>
              <button
                type="button"
                disabled={!online.current}
                onClick={() => {
                  draft.base = draft.confirmed.revision;
                  draft.value = draft.confirmed.settings;
                  draft.dirty = false;
                  draft.message = undefined;
                  render();
                }}
              >
                Use Rio settings
              </button>
            </>
          )}
          <button
            type="button"
            disabled={
              !online.current ||
              !!draft.pending ||
              !draft.dirty ||
              !!conflict ||
              invalid(draft.value)
            }
            onClick={() => void save()}
          >
            Save to Rio
          </button>
          {draft.message && <p role="status">{draft.message}</p>}
        </>
      )}
    </fieldset>
  );
}

function DcsEditor({ session }: { session: string }) {
  const [draft, setDraft] = useState<Pair>();
  const [dirty, setDirty] = useState(false);
  const [saving, setSaving] = useState(false);
  const [status, setStatus] = useState("");
  const retry = useRef<() => void>(() => {});
  useEffect(() => {
    let active = true;
    retry.current = () => {
      void invokeCommand<Pair>("conversation_prompt_settings", { session })
        .then((pair) => {
          if (active) {
            setDraft(pair);
            setStatus("");
          }
        })
        .catch(() => {
          if (active) setStatus("Could not load DCS prompts.");
        });
    };
    retry.current();
    return () => {
      active = false;
    };
  }, [session]);
  async function save() {
    if (!draft || invalid(draft) || saving) return;
    setSaving(true);
    try {
      await invokeCommand("conversation_prompt_settings", {
        session,
        update: draft,
      });
      setDirty(false);
      setStatus("DCS prompts saved.");
    } catch {
      setStatus("Could not confirm that DCS prompts were saved.");
    } finally {
      setSaving(false);
    }
  }
  return (
    <fieldset disabled={saving}>
      <legend>DCS</legend>
      {draft ? (
        <>
          <Fields
            value={draft}
            onChange={(pair) => {
              setDraft(pair);
              setDirty(true);
              setStatus("");
            }}
          />
          <button
            type="button"
            disabled={!dirty || invalid(draft)}
            onClick={() => void save()}
          >
            Save DCS prompts
          </button>
        </>
      ) : (
        status && (
          <button type="button" onClick={() => retry.current()}>
            Retry loading prompts
          </button>
        )
      )}
      {status && <p role="status">{status}</p>}
    </fieldset>
  );
}

export function ConversationPromptSettings({ session }: { session: string }) {
  return (
    <section
      key={session}
      className="conversation-prompts"
      aria-label="Conversation prompts"
    >
      <h2>Conversation prompts</h2>
      <p>
        General settings are shared by everyone paired with this Rio. DCS
        prompts stay on this device.
      </p>
      <GeneralEditor session={session} />
      <DcsEditor session={session} />
    </section>
  );
}
