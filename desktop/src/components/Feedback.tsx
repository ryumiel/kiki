import { useEffect, useState } from "react";
import type { FeedbackDraft } from "../contracts/FeedbackDraft";
import type { FeedbackReply } from "../contracts/FeedbackReply";
import { rioFeedback } from "../core/feedback";
import "./Feedback.css";

const messages: Record<string, string> = {
  offline:
    "Connect to a paired Rio to submit or browse reports. Nothing is saved offline.",
  revoked: "Rio rejected this pairing. Pair again to access reports.",
  unsupported:
    "This connection does not support shared Feedback. Select a paired Rio with Outbox support.",
  unavailable:
    "Rio could not process this request. If the conversation model is unavailable, use the form.",
  needs_observation: "What happened? Reply in the same conversation.",
  ignored: "No report was requested.",
  pending:
    "Rio is still processing this report. Check its status before submitting again.",
  unknown:
    "No confirmed result. Inspect the Outbox before making another report.",
  invalid: "Check the title, observation and correction ID.",
  too_large:
    "The report is too large. Shorten it to fit the 16 KiB Markdown limit.",
  conflict:
    "This request was already used for different content. Inspect the Outbox.",
  denied: "Access denied. Check your Rio pairing.",
  not_found: "This report is unavailable on the selected Rio.",
  invalid_cursor: "The list changed. Refresh the Outbox.",
};

export function Feedback() {
  const [state, setState] = useState<FeedbackReply | null>();
  useEffect(() => {
    let live = true;
    let timer: ReturnType<typeof setTimeout>;
    async function inspect() {
      const next = await rioFeedback("Inspect").catch(() => null);
      if (!live) return;
      setState(next);
      timer = setTimeout(inspect, 1000);
    }
    void inspect();
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, []);
  return (
    <main className="feedback">
      <h1>Feedback</h1>
      {state?.result === "ready" ? (
        <Outbox key={state.connection} state={state} />
      ) : (
        <p role="status">
          {state
            ? (messages[state.result] ?? messages.offline)
            : state === null
              ? messages.offline
              : "Checking Rio connection…"}
        </p>
      )}
    </main>
  );
}

function Outbox({ state }: { state: FeedbackReply }) {
  const [page, setPage] = useState<FeedbackReply>();
  const [original, setOriginal] = useState<FeedbackReply>();
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [text, setText] = useState("");
  const [draftConversation, setDraftConversation] = useState(
    state.conversation,
  );
  const [clarification, setClarification] = useState<string>();
  if (draftConversation !== state.conversation) {
    setDraftConversation(state.conversation);
    if (text || clarification) {
      setText("");
      setClarification(undefined);
      setNotice(
        "The conversation changed. Review your request before sending another message.",
      );
    }
  }
  const [draft, setDraft] = useState({
    title: "",
    observation: "",
    expected: "",
    steps: "",
    corrects: "",
  });
  const [pending, setPending] = useState<"form" | "text">();
  const connection = state.connection;
  async function run(action: FeedbackDraft) {
    setBusy(true);
    setError("");
    setNotice("");
    if (typeof action === "object" && "Text" in action)
      setClarification(undefined);
    try {
      const result = await rioFeedback(action, connection);
      if (result.connection !== connection)
        throw new Error("Rio connection changed.");
      if (
        typeof action === "object" &&
        result.uncertain &&
        !result.form_available
      ) {
        if ("Submit" in action) setPending("form");
        if ("Text" in action) setPending("text");
      }
      if (action === "Status" && (!result.uncertain || result.form_available))
        setPending(undefined);
      if (
        result.result === "error" &&
        result.uncertain &&
        result.form_available
      )
        setError(
          "The earlier message is still unconfirmed. Check its status again or use the form for a separate report.",
        );
      else if (result.result === "error" && result.uncertain)
        setError(
          "Save not confirmed. Check submission status on this Rio first. If no model is available and no report was saved, use the form.",
        );
      else if (result.result === "error")
        setError(
          messages[result.reason ?? ""] ??
            "Rio could not complete this request.",
        );
      else if (result.result === "committed_local") {
        const sync = result.sync_status;
        const notice = !sync
          ? "Saved locally in Primary."
          : ["pushed", "pulled", "up_to_date"].includes(sync)
            ? "Saved locally in Primary and synchronized."
            : sync === "unknown"
              ? "Saved locally in Primary. Sync could not be confirmed."
              : sync === "skipped"
                ? "Saved locally in Primary. Sync was skipped."
                : "Saved locally in Primary. Sync failed. Request sync separately.";
        setNotice(notice);
        if (action === "Status" && (pending === "text" || state.uncertain))
          setText("");
      } else if (result.result === "saved" && result.record_id) {
        setNotice(`Saved on Rio · ${result.record_id}`);
        if (action === "Status" && pending === "text") setText("");
        if (
          (typeof action === "object" && "Submit" in action) ||
          (action === "Status" && pending === "form")
        )
          setDraft({
            title: "",
            observation: "",
            expected: "",
            steps: "",
            corrects: "",
          });
      } else if (
        result.result === "needs_observation" &&
        typeof action === "object" &&
        "Text" in action
      ) {
        setClarification(action.Text.conversation);
      } else if (result.result === "ok") {
        if (result.markdown !== null) setOriginal(result);
        else {
          setPage(result);
          setOriginal(undefined);
        }
      } else
        setNotice(
          messages[result.result] ?? "Check the Outbox for this report.",
        );
      if (
        typeof action === "object" &&
        "Text" in action &&
        !result.uncertain &&
        result.result !== "error"
      )
        setText("");
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  }
  async function copy() {
    if (!original?.markdown) return;
    setError("");
    setBusy(true);
    try {
      const current = await rioFeedback("Inspect");
      if (current.connection !== connection || current.result !== "ready")
        throw new Error();
      await navigator.clipboard.writeText(original.markdown);
      setNotice("Original Markdown copied.");
    } catch {
      setError("Could not copy. Check the connection and clipboard access.");
    } finally {
      setBusy(false);
    }
  }
  const { title, observation, expected, steps, corrects } = draft;
  function field(key: keyof typeof draft, label: string, multiline = false) {
    const Control = multiline ? "textarea" : "input";
    return (
      <label htmlFor={`feedback-${key}`}>
        {label}
        <Control
          id={`feedback-${key}`}
          value={draft[key]}
          onChange={(event) =>
            setDraft({ ...draft, [key]: event.target.value })
          }
        />
      </label>
    );
  }
  return (
    <>
      <p>
        Connected to <strong>{state.host}</strong>. All paired clients can read
        these reports. Share only what you intend to disclose.
      </p>
      {error && <p role="alert">{error}</p>}
      {notice && <p role="status">{notice}</p>}
      {state.voice && (
        <p>
          Voice ·{" "}
          {state.voice === "saved" && state.voice_record
            ? `Saved on Rio · ${state.voice_record}`
            : (messages[state.voice] ?? "Check the Outbox.")}
        </p>
      )}
      {state.voice_check &&
        (state.voice === "unknown" ||
          state.voice === "error" ||
          state.voice === "pending") && (
          <p>Check again to look up the preceding voice turn.</p>
        )}
      {state.voice_check && (
        <button
          type="button"
          disabled={busy}
          onClick={() => void run("VoiceStatus")}
        >
          Check recent voice report
        </button>
      )}
      {(state.uncertain || pending || state.status_check) && (
        <button
          type="button"
          disabled={busy}
          onClick={() => void run("Status")}
        >
          Check submission status
        </button>
      )}
      {state.uncertain && state.form_available && (
        <p>
          Check the earlier message before sending another. The form is
          available for a separate report.
        </p>
      )}
      <fieldset disabled={busy || !state.form_available || !!pending}>
        <legend>Report a problem</legend>
        {field("title", "Title")}
        {field("observation", "What happened?", true)}
        <details>
          <summary>Optional details</summary>
          {field("expected", "Expected behavior", true)}
          {field("steps", "Steps to reproduce", true)}
          {field("corrects", "Earlier report ID to correct")}
        </details>
        <button
          type="button"
          disabled={!title.trim() || !observation.trim()}
          onClick={() =>
            void run({
              Submit: {
                title,
                observation,
                expected: expected || null,
                steps: steps || null,
                corrects: corrects || null,
              },
            })
          }
        >
          Submit to Rio
        </button>
        <details>
          <summary>Ask Rio in conversation</summary>
          <p>
            Ask the model to record feedback in Primary. Sync requires an
            explicit request. Use the form above for the Outbox.
          </p>
          {clarification && (
            <p role="status">
              {clarification === state.conversation
                ? messages.needs_observation
                : "The conversation changed. Start a new request."}
            </p>
          )}
          <label>
            Message
            <textarea
              disabled={state.uncertain}
              value={text}
              onChange={(event) => setText(event.target.value)}
            />
          </label>
          <button
            type="button"
            disabled={state.uncertain || !text.trim()}
            onClick={() =>
              void run({ Text: { conversation: state.conversation, text } })
            }
          >
            Send message
          </button>
        </details>
      </fieldset>
      <fieldset disabled={busy}>
        <legend>Shared Outbox</legend>
        <button
          type="button"
          onClick={() => void run({ List: { cursor: null } })}
        >
          {page ? "Refresh reports" : "Browse reports"}
        </button>
        {page?.items.length === 0 && <p>No reports on this page.</p>}
        {page?.items.map((item) => (
          <button
            type="button"
            key={item.record_id}
            onClick={() => void run({ Read: { record_id: item.record_id } })}
          >
            {item.title} · {item.created_at}
            <br />
            {item.record_id}
          </button>
        ))}
        {page?.next_cursor && (
          <button
            type="button"
            onClick={() => void run({ List: { cursor: page.next_cursor } })}
          >
            Older reports
          </button>
        )}
        {original && (
          <article>
            <h2>Original Markdown</h2>
            <p>{original.record_id}</p>
            <p>
              SHA-256 · <code>{original.sha256}</code>
            </p>
            <pre>{original.markdown}</pre>
            <button type="button" onClick={() => void copy()}>
              Copy original Markdown
            </button>
          </article>
        )}
      </fieldset>
    </>
  );
}
