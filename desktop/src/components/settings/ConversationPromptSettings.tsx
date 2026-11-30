import { useEffect, useState } from "react";
import { invokeCommand } from "../../core/invoke";

type PromptPair = { user_profile: string; ai_persona: string };
type Prompts = { general: PromptPair; dcs: PromptPair };

const contexts = [
  ["general", "General Conversation"],
  ["dcs", "DCS"],
] as const;
const fields = [
  ["user_profile", "User Profile"],
  ["ai_persona", "AI Persona"],
] as const;
const byteLimit = 2048;
const utf8 = new TextEncoder();

export function ConversationPromptSettings({ session }: { session: string }) {
  const [draft, setDraft] = useState<Prompts | null>(null);
  const [dirty, setDirty] = useState(false);
  const [saving, setSaving] = useState(false);
  const [status, setStatus] = useState<string | null>(null);
  const [readFailed, setReadFailed] = useState(false);

  useEffect(() => {
    if (readFailed) return;
    let active = true;
    void invokeCommand<Prompts>("conversation_prompt_settings", { session })
      .then((prompts) => {
        if (active) setDraft(prompts);
      })
      .catch(() => {
        if (active) setReadFailed(true);
      });
    return () => {
      active = false;
    };
  }, [session, readFailed]);

  const tooLong =
    draft !== null &&
    contexts.some(([context]) =>
      fields.some(
        ([field]) => utf8.encode(draft[context][field]).length > byteLimit,
      ),
    );

  async function save() {
    if (!draft || saving || !dirty || tooLong) return;
    setSaving(true);
    setStatus(null);
    try {
      await invokeCommand<Prompts>("conversation_prompt_settings", {
        session,
        update: draft,
      });
      setDirty(false);
      setStatus("Prompts saved.");
    } catch {
      setStatus("Could not confirm that prompts were saved.");
    } finally {
      setSaving(false);
    }
  }

  return (
    <section className="conversation-prompts" aria-label="Conversation prompts">
      <h2>Conversation prompts</h2>
      {draft && (
        <>
          <p>Leave fields empty to use the defaults.</p>
          {contexts.map(([context, title]) => (
            <fieldset key={context} disabled={saving}>
              <legend>{title}</legend>
              {fields.map(([field, label]) => (
                <label key={field}>
                  {label}
                  <textarea
                    value={draft[context][field]}
                    onChange={(event) => {
                      const value = event.currentTarget.value;
                      setDraft(
                        (current) =>
                          current && {
                            ...current,
                            [context]: { ...current[context], [field]: value },
                          },
                      );
                      setDirty(true);
                      setStatus(null);
                    }}
                  />
                </label>
              ))}
            </fieldset>
          ))}
          {tooLong && (
            <p role="alert">Each prompt must be 2048 UTF-8 bytes or fewer.</p>
          )}
          <button
            type="button"
            onClick={() => void save()}
            disabled={!dirty || saving || tooLong}
          >
            Save prompts
          </button>
          {status && <p role="status">{status}</p>}
        </>
      )}
      {!draft && readFailed && (
        <>
          <p role="alert">Could not load conversation prompts.</p>
          <button type="button" onClick={() => setReadFailed(false)}>
            Retry loading prompts
          </button>
        </>
      )}
      {!draft && !readFailed && <p role="status">Loading prompts…</p>}
    </section>
  );
}
