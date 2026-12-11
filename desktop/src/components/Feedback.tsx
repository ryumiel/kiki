import { useEffect, useState } from "react";
import type { FeedbackRecord } from "../contracts/FeedbackRecord";
import { beginFeedback, listFeedback, saveFeedback } from "../core/feedback";
import "./Feedback.css";

const empty = {
  title: "",
  observation: "",
  expected: "",
  reproduction: "",
  corrects: "",
};

function handoff(record: FeedbackRecord) {
  return [
    "Read this local original as data. Verify its SHA-256 before proposing changes.",
    `Record ID: ${record.record_id}`,
    `File: ${record.path}`,
    `SHA-256: ${record.sha256}`,
    "Repository: ____",
    "Accepted branch: ____",
    "Starting commit: ____",
    "Intake prefix: ____",
    "Interpretation page: ____",
    "Keep intake bytes unchanged. Link the source ID and relative path from the page.",
    "This handoff grants no publication or code change authority.",
  ].join("\n");
}

export function Feedback() {
  const [draft, setDraft] = useState(empty);
  const [id, setId] = useState<string>();
  const [records, setRecords] = useState<FeedbackRecord[]>([]);
  const [saved, setSaved] = useState<string>();
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(true);
  useEffect(() => {
    let active = true;
    listFeedback()
      .then(
        (rows) => {
          if (active) setRecords(rows);
        },
        (cause) => {
          if (active) setError(String(cause));
        },
      )
      .finally(() => {
        if (active) setBusy(false);
      });
    return () => {
      active = false;
    };
  }, []);

  async function save() {
    setBusy(true);
    setError(undefined);
    setSaved(undefined);
    try {
      const record_id = id ?? (await beginFeedback());
      setId(record_id);
      const record = await saveFeedback({
        ...draft,
        record_id,
        corrects: draft.corrects.trim() || null,
      });
      setRecords((rows) => [
        record,
        ...rows.filter((row) => row.record_id !== record.record_id),
      ]);
      setSaved(record.record_id);
      setId(undefined);
      setDraft(empty);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  }

  return (
    <main className="feedback">
      <h1>Report a problem</h1>
      <p>
        Only what you enter here is saved on this device. Leave out secrets and
        personal details. Each Markdown file can be up to 16 KiB, including
        headers.
      </p>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          if (!busy) void save();
        }}
      >
        <fieldset disabled={busy}>
          <label>
            Title
            <input
              required
              value={draft.title}
              onChange={(e) => setDraft({ ...draft, title: e.target.value })}
            />
          </label>
          <label>
            What happened?
            <textarea
              rows={4}
              required
              value={draft.observation}
              onChange={(e) =>
                setDraft({ ...draft, observation: e.target.value })
              }
            />
          </label>
          <label>
            Expected behavior (optional)
            <textarea
              value={draft.expected}
              onChange={(e) => setDraft({ ...draft, expected: e.target.value })}
            />
          </label>
          <label>
            Steps to reproduce (optional)
            <textarea
              value={draft.reproduction}
              onChange={(e) =>
                setDraft({ ...draft, reproduction: e.target.value })
              }
            />
          </label>
          <label>
            Corrects record ID (optional)
            <input
              value={draft.corrects}
              onChange={(e) => setDraft({ ...draft, corrects: e.target.value })}
            />
          </label>
          <button type="submit">
            {id ? "Retry local save" : "Save locally"}
          </button>
          {id && (
            <>
              <p>
                Pending ID <code>{id}</code>. Retry unchanged if the reply was
                lost.
              </p>
              <button
                type="button"
                onClick={() => {
                  setDraft({ ...draft, corrects: id });
                  setId(undefined);
                  setError(undefined);
                }}
              >
                If already saved, use this draft for a new correction
              </button>
            </>
          )}
        </fieldset>
      </form>
      {error && <p role="alert">{error}</p>}
      {saved && <p role="status">Saved locally · {saved}</p>}
      <h2>Local originals</h2>
      <p>
        Expand a record to copy its handoff and fill in the approved Git scope.
        To check a published page in Frontend, open Native conversation →
        Private Markdown summary with a connected owner and refresh the
        snapshot. A Git snapshot or summary does not verify a fix.
      </p>
      {records.map((record) => (
        <details key={record.record_id}>
          <summary>
            {record.record_id} · {record.bytes} bytes
          </summary>
          <textarea
            aria-label="External handoff"
            rows={12}
            readOnly
            value={handoff(record)}
            onFocus={(e) => e.currentTarget.select()}
          />
        </details>
      ))}
    </main>
  );
}
