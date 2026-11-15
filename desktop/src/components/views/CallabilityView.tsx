import { useCallback, useEffect, useRef, useState } from "react";
import type {
  CallabilityEntry,
  RecipientClass,
} from "../../core/testRecognitionApi";
import {
  listCapabilities,
  listRecipientClasses,
} from "../../core/testRecognitionApi";

const POLL_INTERVAL_MS = 2000;

function CooldownTimer({ initialMs }: { initialMs: number }) {
  const [remaining, setRemaining] = useState(initialMs);
  const startRef = useRef(Date.now());

  useEffect(() => {
    setRemaining(initialMs);
    startRef.current = Date.now();
    const interval = setInterval(() => {
      const elapsed = Date.now() - startRef.current;
      const next = Math.max(0, initialMs - elapsed);
      setRemaining(next);
      if (next === 0) clearInterval(interval);
    }, 100);
    return () => clearInterval(interval);
  }, [initialMs]);

  if (remaining <= 0) return null;
  const secs = (remaining / 1000).toFixed(1);
  return <span className="callability-cooldown">cooldown {secs}s</span>;
}

interface GroupedEntries {
  callable: CallabilityEntry[];
  blocked: CallabilityEntry[];
}

function groupEntries(entries: CallabilityEntry[]): GroupedEntries {
  const callable: CallabilityEntry[] = [];
  const blocked: CallabilityEntry[] = [];
  for (const e of entries) {
    if (e.callable) callable.push(e);
    else blocked.push(e);
  }
  return { callable, blocked };
}

function EntryRow({ entry }: { entry: CallabilityEntry }) {
  const hasCooldown =
    entry.cooldown_remaining_ms !== undefined &&
    entry.cooldown_remaining_ms > 0;
  return (
    <div
      className={`callability-entry${entry.callable ? " callability-entry--callable" : " callability-entry--blocked"}`}
    >
      <div className="callability-entry-header">
        <span
          className={`callability-badge${entry.callable ? " callability-badge--ok" : " callability-badge--blocked"}`}
        >
          {entry.callable ? "OK" : "BLOCKED"}
        </span>
        <span className="callability-id">{entry.id}</span>
        {entry.kind && <span className="callability-kind">{entry.kind}</span>}
        {entry.recipient_class && (
          <span className="callability-class">{entry.recipient_class}</span>
        )}
      </div>
      {entry.blocked_reason && (
        <div className="callability-blocked-reason">{entry.blocked_reason}</div>
      )}
      {hasCooldown && entry.cooldown_remaining_ms !== undefined && (
        <CooldownTimer initialMs={entry.cooldown_remaining_ms} />
      )}
    </div>
  );
}

export function CallabilityView({
  projection,
}: {
  projection?: CallabilityEntry[];
} = {}) {
  const projected = projection !== undefined;
  const [entries, setEntries] = useState<CallabilityEntry[]>([]);
  const [recipientClasses, setRecipientClasses] = useState<RecipientClass[]>(
    [],
  );
  const [selectedClass, setSelectedClass] = useState<RecipientClass | "">("");
  const [search, setSearch] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);

  const fetchEntries = useCallback(async () => {
    try {
      const data = await listCapabilities(
        (selectedClass as RecipientClass | undefined) || undefined,
      );
      setEntries(data);
      setError(null);
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }, [selectedClass]);

  // Load recipient classes once
  useEffect(() => {
    if (projected) return;
    listRecipientClasses()
      .then(setRecipientClasses)
      .catch(() => {});
  }, [projected]);

  // Poll on mount and every 2s, reset on filter change
  useEffect(() => {
    if (projected) return;
    setLoading(true);
    fetchEntries();
    const timer = setInterval(fetchEntries, POLL_INTERVAL_MS);
    return () => clearInterval(timer);
  }, [fetchEntries, projected]);

  // Apply search filter client-side
  const lowerSearch = search.toLowerCase();
  const visibleEntries = projection ?? entries;
  const classes = projection
    ? [
        ...new Set(projection.flatMap((entry) => entry.recipient_class ?? [])),
      ].sort()
    : recipientClasses;
  const failed = !projected && error;
  const pending = !projected && loading;
  const filtered = visibleEntries.filter(
    (e) =>
      (!projected || !selectedClass || e.recipient_class === selectedClass) &&
      (!lowerSearch ||
        e.id.toLowerCase().includes(lowerSearch) ||
        (e.recipient_class ?? "").toLowerCase().includes(lowerSearch) ||
        (e.blocked_reason ?? "").toLowerCase().includes(lowerSearch)),
  );

  const { callable, blocked } = groupEntries(filtered);

  return (
    <div className="callability-view">
      <div className="callability-toolbar">
        <input
          className="callability-search"
          type="search"
          placeholder="Search commands..."
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          aria-label="Search commands"
        />
        <select
          className="callability-class-filter"
          value={selectedClass}
          onChange={(e) =>
            setSelectedClass(e.target.value as RecipientClass | "")
          }
          aria-label="Filter by recipient class"
        >
          <option value="">All Classes</option>
          {classes.map((cls) => (
            <option key={cls} value={cls}>
              {cls}
            </option>
          ))}
        </select>
      </div>

      {failed && (
        <div className="callability-empty">
          Connect to DCS to see available commands.
        </div>
      )}

      {!failed && pending && (
        <div className="callability-empty">Loading...</div>
      )}

      {!failed && !pending && filtered.length === 0 && (
        <div className="callability-empty">
          {visibleEntries.length === 0
            ? "Connect to DCS to see available commands."
            : "No commands match your search."}
        </div>
      )}

      {!failed && !pending && callable.length > 0 && (
        <section className="callability-section">
          <div className="callability-section-header callability-section-header--ok">
            Available ({callable.length})
          </div>
          <div className="callability-list">
            {callable.map((e) => (
              <EntryRow key={e.id} entry={e} />
            ))}
          </div>
        </section>
      )}

      {!failed && !pending && blocked.length > 0 && (
        <section className="callability-section">
          <div className="callability-section-header callability-section-header--blocked">
            Blocked ({blocked.length})
          </div>
          <div className="callability-list">
            {blocked.map((e) => (
              <EntryRow key={e.id} entry={e} />
            ))}
          </div>
        </section>
      )}
    </div>
  );
}
