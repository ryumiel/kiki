import { useCallback, useEffect, useRef, useState } from "react";
import type { MarkdownInspectorAction } from "../contracts/MarkdownInspectorAction";
import type { MarkdownInspectorView } from "../contracts/MarkdownInspectorView";
import type { MarkdownSource } from "../contracts/MarkdownSource";
import { markdownInspector } from "../core/deploymentApi";

const fields: [keyof MarkdownSource, string][] = [
  ["alias", "Source name"],
  ["repository", "Local repository folder"],
  ["branch", "Branch"],
  ["path", "Markdown path"],
];

export function MarkdownInspector({
  epoch,
  conversationId,
}: {
  epoch: string;
  conversationId: string;
}) {
  const [source, setSource] = useState<MarkdownSource>({
    alias: "",
    repository: "",
    branch: "",
    path: "",
  });
  const [view, setView] = useState<MarkdownInspectorView>();
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [cancelUnconfirmed, setCancelUnconfirmed] = useState(false);
  const revision = useRef(0);

  const run = useCallback(
    async (action: MarkdownInspectorAction) => {
      const current = ++revision.current;
      setBusy(true);
      setError(undefined);
      if (action.op === "revoke") {
        setView(undefined);
        setCancelUnconfirmed(true);
      }
      try {
        const next = await markdownInspector(epoch, conversationId, action);
        if (current === revision.current) {
          setView(next);
          if (action.op === "revoke") setCancelUnconfirmed(false);
        }
      } catch (cause: unknown) {
        if (current === revision.current) {
          setError(
            cause && typeof cause === "object" && "message" in cause
              ? String(cause.message)
              : String(cause),
          );
        }
      } finally {
        if (current === revision.current) setBusy(false);
      }
    },
    [epoch, conversationId],
  );

  const pending = view?.result?.status === "pending";
  useEffect(() => {
    if (!open || busy || error || cancelUnconfirmed || (view && !pending))
      return;
    const timer = window.setTimeout(
      () => void run({ op: "inspect" }),
      pending ? 350 : 0,
    );
    return () => window.clearTimeout(timer);
  }, [open, busy, error, cancelUnconfirmed, view, pending, run]);

  return (
    <details
      className="client-markdown-inspector"
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <summary>Private Markdown summary</summary>
      {error && <p role="alert">{error}</p>}
      {cancelUnconfirmed || view?.revoking ? (
        <button
          type="button"
          disabled={busy}
          onClick={() => void run({ op: "revoke" })}
        >
          {busy ? "Confirming revocation…" : "Confirm revocation with Rio"}
        </button>
      ) : view?.snapshot ? (
        <>
          <p>
            {view.snapshot.alias} · {view.snapshot.branch}/{view.snapshot.path}{" "}
            ·{" "}
            <code title={view.snapshot.commit}>
              {view.snapshot.commit.slice(0, 12)}
            </code>{" "}
            · {view.snapshot.bytes.toLocaleString()} bytes
          </p>
          <p>
            Source blob <code>{view.snapshot.blob}</code> · observed{" "}
            {view.snapshot.observed_at}
          </p>
          <button
            type="button"
            disabled={busy}
            onClick={() => void run({ op: "refresh" })}
          >
            Refresh snapshot
          </button>
          <button
            type="button"
            disabled={busy || pending}
            onClick={() => void run({ op: "summarize" })}
          >
            Summarize with Rio
          </button>
          {error && (
            <button
              type="button"
              disabled={busy}
              onClick={() => void run({ op: "inspect" })}
            >
              Check inspector status
            </button>
          )}
          <button type="button" onClick={() => void run({ op: "revoke" })}>
            Revoke access
          </button>
          {view.result && (
            <div aria-live="polite">
              <p>{statusLabel(view.result.status)}</p>
              {view.result.old_snapshot && (
                <p>
                  From an earlier snapshot{" "}
                  <code title={view.result.snapshot.commit}>
                    {view.result.snapshot.commit.slice(0, 12)}
                  </code>
                </p>
              )}
              {view.result.text && (
                <div
                  style={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere" }}
                >
                  {view.result.text}
                </div>
              )}
            </div>
          )}
        </>
      ) : (
        <form
          onSubmit={(event) => {
            event.preventDefault();
            void run({ op: "grant", source });
          }}
        >
          <p>
            Allow Kiki to read one committed file. Summarizing sends its
            contents to Rio.
          </p>
          {fields.map(([field, label]) => (
            <label key={field}>
              {label}
              <input
                required
                value={source[field]}
                onChange={(event) => {
                  const value = event.currentTarget.value;
                  setSource((previous) => ({ ...previous, [field]: value }));
                }}
              />
            </label>
          ))}
          <button type="submit" disabled={busy}>
            Grant read access
          </button>
          {view?.revocation && (
            <p role="status">
              {view.revocation === "cancelled_after_dispatch"
                ? "Access revoked. Rio had already claimed the task."
                : view.revocation === "cancelled_before_dispatch"
                  ? "Access revoked. Rio cancelled before dispatch."
                  : "Access revoked. No task remains pending."}
            </p>
          )}
        </form>
      )}
    </details>
  );
}

const statusLabel = (
  status: NonNullable<MarkdownInspectorView["result"]>["status"],
) =>
  ({
    pending: "Summarizing privately…",
    completed: "Summary ready",
    cancelled: "Summary cancelled",
    timeout: "Summary timed out",
    failed: "Summary failed",
    busy: "Rio is busy with another private task. Try again.",
    unsupported: "This Rio provider does not support private summaries.",
    expired: "Summary expired",
    unknown: "Rio has no record of this summary.",
    conflict: "Summary request conflicted with another task.",
    stale: "This summary request belongs to an earlier session.",
  })[status];
