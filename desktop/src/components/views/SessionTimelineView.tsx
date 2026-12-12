import type React from "react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { SessionEventRecord } from "../../core/coreApi";
import { getSessionEvents } from "../../core/coreApi";
import type { PttSlotInfo, PttTxSlot } from "../../core/pttApi";
import * as pttApi from "../../core/pttApi";
import type { LogMessage } from "../../lib/transcript-dedup";
import { useSessionStore } from "../../stores/sessionStore";
import { useUiStore } from "../../stores/uiStore";
import type {
  ActionOutcomeEvent,
  AmbiguousRecipientEvent,
  AudioBackpressureEvent,
  FallbackEngagedEvent,
  RecognitionFinalEvent,
  ToolBlockedEvent,
  ToolCompletedEvent,
  ToolDispatchedEvent,
  UxEvent,
  VoiceSessionEvent,
} from "../../types/ux-events";

// ── Types ────────────────────────────────────────────────────────────────────

type EventCategory = "voice" | "comms" | "actions" | "system";

interface FilterState {
  voice: boolean;
  comms: boolean;
  actions: boolean;
  system: boolean;
}

/** Unified timeline entry — wraps live or historical events. */
interface TimelineEntry {
  id: string;
  timestamp: number; // ms since epoch
  category: EventCategory;
  kind: string;
  summary: string;
  traceId?: string;
  isHistorical: boolean;
  raw: unknown;
}

// ── Helpers ──────────────────────────────────────────────────────────────────

function formatTime(ts: number): string {
  return new Date(ts).toLocaleTimeString([], {
    hour12: false,
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
}

// ── Converters: live events → TimelineEntry ───────────────────────────────

// IDs assume store event arrays are append-only. If store prepends/rotates,
// idx-based IDs would shift.
function voiceSessionEventToEntry(
  evt: VoiceSessionEvent,
  idx: number,
): TimelineEntry | null {
  const ts = new Date(evt.observed_at).getTime();
  switch (evt.kind) {
    case "recognition_final": {
      const e = evt as RecognitionFinalEvent;
      return {
        id: `ux-${evt.kind}-${ts}-${idx}`,
        timestamp: ts,
        category: "voice",
        kind: "recognition_final",
        summary: e.intent_id
          ? `Matched: ${e.intent_id} — "${e.raw_transcript}"`
          : `No match — "${e.raw_transcript}"`,
        traceId: e.trace_id ?? undefined,
        isHistorical: false,
        raw: evt,
      };
    }
    case "fallback_engaged": {
      const e = evt as FallbackEngagedEvent;
      return {
        id: `ux-${evt.kind}-${ts}-${idx}`,
        timestamp: ts,
        category: "voice",
        kind: "fallback_engaged",
        summary: `Fallback (${e.recipient_class}): ${e.reason}`,
        isHistorical: false,
        raw: evt,
      };
    }
    case "ambiguous_recipient": {
      return {
        id: `ux-${evt.kind}-${ts}-${idx}`,
        timestamp: ts,
        category: "voice",
        kind: "ambiguous_recipient",
        summary: `Ambiguous recipient — candidates: ${(evt as AmbiguousRecipientEvent).candidates?.join(", ")}`,
        isHistorical: false,
        raw: evt,
      };
    }
    case "recognition_partial":
      return null;
    case "ptt_session_begin":
    case "ptt_session_end":
      return null;
    default:
      return null;
  }
}

function actionOutcomeEventToEntry(
  evt: ActionOutcomeEvent,
  idx: number,
): TimelineEntry | null {
  const ts = new Date(evt.observed_at).getTime();
  switch (evt.kind) {
    case "tool_dispatched": {
      const e = evt as ToolDispatchedEvent;
      return {
        id: `action-${evt.kind}-${ts}-${idx}`,
        timestamp: ts,
        category: "actions",
        kind: "tool_dispatched",
        summary: `Dispatched: ${e.intent_id}`,
        traceId: e.trace_id,
        isHistorical: false,
        raw: evt,
      };
    }
    case "tool_queued":
    case "tool_completed": {
      const e = evt as ToolCompletedEvent;
      return {
        id: `action-${evt.kind}-${ts}-${idx}`,
        timestamp: ts,
        category: "actions",
        kind: evt.kind,
        summary: `${evt.kind === "tool_queued" ? "Queued" : "Completed"}: ${e.intent_id}`,
        traceId: e.trace_id,
        isHistorical: false,
        raw: evt,
      };
    }
    case "tool_blocked": {
      const e = evt as ToolBlockedEvent;
      return {
        id: `action-${evt.kind}-${ts}-${idx}`,
        timestamp: ts,
        category: "actions",
        kind: "tool_blocked",
        summary: `Blocked: ${e.intent_id} — ${e.blocked_reason}`,
        traceId: e.trace_id,
        isHistorical: false,
        raw: evt,
      };
    }
    default:
      return null;
  }
}

function uxEventToEntry(evt: UxEvent, idx: number): TimelineEntry | null {
  const ts = new Date(evt.observed_at).getTime();
  switch (evt.kind) {
    case "audio_backpressure": {
      return {
        id: `ux-${evt.kind}-${ts}-${idx}`,
        timestamp: ts,
        category: "system",
        kind: "audio_backpressure",
        summary: `Audio backpressure — ${(evt as AudioBackpressureEvent).delta_dropped_ms}ms lost`,
        isHistorical: false,
        raw: evt,
      };
    }
    case "audio_capture_failed":
      return {
        id: `ux-${evt.kind}-${ts}-${idx}`,
        timestamp: ts,
        category: "system",
        kind: "audio_capture_failed",
        summary: `Audio capture failed — ${evt.error}`,
        isHistorical: false,
        raw: evt,
      };
    default:
      return null;
  }
}

function messageToEntry(msg: LogMessage): TimelineEntry {
  return {
    id: `msg-${msg.id}`,
    timestamp: msg.timestamp,
    category: "comms",
    kind: "transcript",
    summary: `[${msg.speaker}] ${msg.text}`,
    isHistorical: false,
    raw: msg,
  };
}

function historicalToEntry(
  rec: SessionEventRecord,
  idx: number,
): TimelineEntry {
  const summary =
    rec.kind === "ToolExecuted"
      ? `[Historical] ${rec.outcome === "queued" ? "Queued" : rec.executed ? "Executed" : "Blocked"}: ${rec.intent ?? "?"}`
      : `[Historical] Error: ${rec.message ?? ""}`;
  return {
    id: `hist-${rec.timestamp_ms}-${rec.kind}-${idx}`,
    timestamp: rec.timestamp_ms,
    category: rec.kind === "ToolExecuted" ? "actions" : "system",
    kind: rec.kind,
    summary,
    traceId: rec.trace_id ?? undefined,
    isHistorical: true,
    raw: rec,
  };
}

function findLiveReplacement(
  historical: TimelineEntry,
  liveActions: TimelineEntry[],
): TimelineEntry | undefined {
  if (historical.kind !== "ToolExecuted" || !historical.traceId) return;

  const record = historical.raw as SessionEventRecord;
  if (!record.intent || typeof record.executed !== "boolean") return;

  return liveActions.find((live) => {
    if (
      live.traceId !== historical.traceId ||
      (live.kind !== "tool_queued" &&
        live.kind !== "tool_completed" &&
        live.kind !== "tool_blocked")
    ) {
      return false;
    }
    const outcome = live.raw as ActionOutcomeEvent;
    const hasSameTerminalMeaning =
      (record.outcome === "queued"
        ? live.kind === "tool_queued"
        : record.executed && live.kind === "tool_completed") ||
      (!record.executed && live.kind === "tool_blocked");
    return outcome.intent_id === record.intent && hasSameTerminalMeaning;
  });
}

// ── Category badge ────────────────────────────────────────────────────────────

function categoryIcon(category: EventCategory): string {
  switch (category) {
    case "voice":
      return "MIC";
    case "comms":
      return "MSG";
    case "actions":
      return "ACT";
    case "system":
      return "SYS";
  }
}

function kindClass(entry: TimelineEntry): string {
  switch (entry.kind) {
    case "tool_completed":
    case "recognition_final":
      return "ok";
    case "tool_blocked":
    case "fallback_engaged":
    case "audio_backpressure":
      return "warning";
    case "tool_queued":
    case "tool_dispatched":
      return "info";
    case "Error":
      return "error";
    default:
      return "";
  }
}

// ── Dev PTT Controls ─────────────────────────────────────────────────────────

const PTT_CHANNELS: PttTxSlot[] = ["TX1", "TX2", "TX3", "TX4"];

const DevPttControls: React.FC = () => {
  const devPttOverrides = useUiStore((s) => s.devPttOverrides);
  const toggleDevPtt = useUiStore((s) => s.toggleDevPtt);
  const [slotInfos, setSlotInfos] = useState<PttSlotInfo[]>([]);

  useEffect(() => {
    let cancelled = false;
    pttApi
      .getPttSlotInfo()
      .then((infos) => {
        if (!cancelled) setSlotInfos(infos);
      })
      .catch((e) => console.error("get_ptt_slot_info failed:", e));
    return () => {
      cancelled = true;
    };
  }, []);

  return (
    <div className="timeline-dev-ptt">
      {PTT_CHANNELS.map((channel) => {
        const info = slotInfos.find((s) => s.slot === channel);
        const label = info ? `${channel} (${info.label})` : channel;
        const active = devPttOverrides[channel];
        return (
          <button
            type="button"
            key={channel}
            className={`timeline-dev-ptt-btn${active ? " timeline-dev-ptt-btn--active" : ""}`}
            onClick={() => toggleDevPtt(channel)}
          >
            {active ? `Release ${label}` : `Press ${label}`}
          </button>
        );
      })}
    </div>
  );
};

// ── Main component ────────────────────────────────────────────────────────────

export const SessionTimelineView: React.FC = () => {
  // Live store subscriptions
  const messages = useSessionStore((s) => s.messages);
  const voiceSessionEvents = useSessionStore((s) => s.voiceSessionEvents);
  const actionOutcomeEvents = useSessionStore((s) => s.actionOutcomeEvents);
  const uxEvents = useSessionStore((s) => s.uxEvents);
  const pttSession = useSessionStore((s) => s.pttSession);
  const partialText = useSessionStore((s) => s.partialText);

  // Historical
  const [historicalEvents, setHistoricalEvents] = useState<
    SessionEventRecord[]
  >([]);
  const [historicalOffset, setHistoricalOffset] = useState(0);
  const [hasMore, setHasMore] = useState(true);
  const [loadingHistorical, setLoadingHistorical] = useState(false);
  const [historicalError, setHistoricalError] = useState<string | null>(null);
  const PAGE_SIZE = 50;

  // Filter / search
  const [filters, setFilters] = useState<FilterState>({
    voice: true,
    comms: true,
    actions: true,
    system: true,
  });
  const [searchQuery, setSearchQuery] = useState("");
  const [debouncedSearch, setDebouncedSearch] = useState("");
  const searchDebounceRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  // Dev PTT
  const [showDevPtt, setShowDevPtt] = useState(false);

  // Export
  const [exporting, setExporting] = useState(false);
  const [exportError, setExportError] = useState(false);

  // Scroll-to-bottom
  const bottomRef = useRef<HTMLDivElement | null>(null);
  const [autoScroll, setAutoScroll] = useState(true);

  // Debounce search
  useEffect(() => {
    if (searchDebounceRef.current) clearTimeout(searchDebounceRef.current);
    searchDebounceRef.current = setTimeout(() => {
      setDebouncedSearch(searchQuery);
    }, 300);
    return () => {
      if (searchDebounceRef.current) clearTimeout(searchDebounceRef.current);
    };
  }, [searchQuery]);

  // Only the latest request may update history, including errors and loading.
  // A repeated search term or a pending older page must not reclaim ownership.
  const latestRequest = useRef<symbol | null>(null);
  const loadHistorical = useCallback(
    async (offset: number, reset: boolean) => {
      const request = Symbol();
      latestRequest.current = request;
      setLoadingHistorical(true);
      setHistoricalError(null);
      try {
        const results = await getSessionEvents(
          undefined,
          debouncedSearch || undefined,
          offset,
          PAGE_SIZE,
        );
        if (latestRequest.current !== request) return;
        setHistoricalEvents((prev) =>
          reset ? results : [...prev, ...results],
        );
        setHasMore(results.length === PAGE_SIZE);
        setHistoricalOffset(offset + results.length);
      } catch (e) {
        if (latestRequest.current === request) setHistoricalError(String(e));
      } finally {
        if (latestRequest.current === request) setLoadingHistorical(false);
      }
    },
    [debouncedSearch],
  );

  // Reload historical on search change
  useEffect(() => {
    setHistoricalOffset(0);
    setHistoricalEvents([]);
    setHasMore(true);
    loadHistorical(0, true);
    return () => {
      latestRequest.current = null;
    };
  }, [loadHistorical]);

  // Convert live session events to timeline entries.
  const liveVoiceEntries = useMemo<TimelineEntry[]>(() => {
    return voiceSessionEvents
      .map((evt, idx) => voiceSessionEventToEntry(evt, idx))
      .filter((e): e is TimelineEntry => e != null);
  }, [voiceSessionEvents]);

  const liveActionEntries = useMemo<TimelineEntry[]>(() => {
    return actionOutcomeEvents
      .map((evt, idx) => actionOutcomeEventToEntry(evt, idx))
      .filter((e): e is TimelineEntry => e != null);
  }, [actionOutcomeEvents]);

  const liveUxEntries = useMemo<TimelineEntry[]>(() => {
    return uxEvents
      .map((evt, idx) => uxEventToEntry(evt, idx))
      .filter((e): e is TimelineEntry => e != null);
  }, [uxEvents]);

  // Convert messages to timeline entries
  const messageEntries = useMemo<TimelineEntry[]>(() => {
    return messages.filter((m) => m.isFinal && !m.isStatus).map(messageToEntry);
  }, [messages]);

  // Convert historical to entries
  const historicalEntries = useMemo<TimelineEntry[]>(() => {
    return historicalEvents.map((rec, idx) => historicalToEntry(rec, idx));
  }, [historicalEvents]);

  const { visibleHistoricalEntries, replacements } = useMemo(() => {
    const replacements = new Set<TimelineEntry>();
    const visibleHistoricalEntries = historicalEntries.filter((historical) => {
      const replacement = findLiveReplacement(historical, liveActionEntries);
      if (replacement) replacements.add(replacement);
      return !replacement;
    });
    return { visibleHistoricalEntries, replacements };
  }, [historicalEntries, liveActionEntries]);

  // Merge and sort all entries
  const allEntries = useMemo<TimelineEntry[]>(() => {
    const merged = [
      ...liveVoiceEntries,
      ...liveActionEntries,
      ...liveUxEntries,
      ...messageEntries,
      ...visibleHistoricalEntries,
    ];
    merged.sort((a, b) => a.timestamp - b.timestamp);
    return merged;
  }, [
    liveVoiceEntries,
    liveActionEntries,
    liveUxEntries,
    messageEntries,
    visibleHistoricalEntries,
  ]);

  const searchResults = useMemo(() => {
    const q = debouncedSearch.toLowerCase();
    if (!q) return allEntries;
    return allEntries.filter(
      (entry) =>
        entry.summary.toLowerCase().includes(q) ||
        ((entry.isHistorical || replacements.has(entry)) &&
          entry.traceId?.toLowerCase().includes(q)),
    );
  }, [allEntries, replacements, debouncedSearch]);

  const filteredEntries = useMemo(
    () => searchResults.filter((entry) => filters[entry.category]),
    [searchResults, filters],
  );
  const hiddenByCategory = filteredEntries.length < searchResults.length;
  const historicalCount = filteredEntries.filter(
    (entry) => entry.isHistorical,
  ).length;

  // Group entries by traceId for visual linking
  const traceGroups = useMemo<Map<string, string[]>>(() => {
    const map = new Map<string, string[]>();
    for (const entry of filteredEntries) {
      if (entry.traceId) {
        const group = map.get(entry.traceId) ?? [];
        group.push(entry.id);
        map.set(entry.traceId, group);
      }
    }
    return map;
  }, [filteredEntries]);

  // Auto-scroll to bottom
  useEffect(() => {
    if (autoScroll && bottomRef.current) {
      bottomRef.current.scrollIntoView({ behavior: "smooth" });
    }
  }, [autoScroll]);

  // Export via browser download
  const handleExport = () => {
    if (exporting) return;
    setExporting(true);
    setExportError(false);
    let url: string | undefined;
    let anchor: HTMLAnchorElement | undefined;
    try {
      const json = JSON.stringify(filteredEntries, null, 2);
      const blob = new Blob([json], { type: "application/json" });
      url = URL.createObjectURL(blob);
      anchor = document.createElement("a");
      anchor.href = url;
      anchor.download = `session-timeline-${Date.now()}.json`;
      document.body.appendChild(anchor);
      anchor.click();
    } catch (e) {
      console.error("Export failed:", e);
      setExportError(true);
    } finally {
      anchor?.remove();
      if (url) URL.revokeObjectURL(url);
      setExporting(false);
    }
  };

  const toggleFilter = (cat: EventCategory) => {
    setFilters((prev) => ({ ...prev, [cat]: !prev[cat] }));
  };

  return (
    <div className="tab-content session-timeline-tab">
      {/* PTT Status Banner (sticky) */}
      {pttSession.active && (
        <div className="panel timeline-ptt-banner">
          TRANSMITTING — channel {pttSession.channel ?? "?"}
          {partialText && (
            <span className="timeline-ptt-partial">"{partialText}"</span>
          )}
        </div>
      )}

      {/* Controls */}
      <div className="panel timeline-controls">
        {/* Search */}
        <div className="timeline-search-row">
          <input
            type="text"
            placeholder="Search timeline..."
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
            className="timeline-search-input"
          />
          <button
            type="button"
            onClick={handleExport}
            disabled={exporting}
            className="timeline-toolbar-btn"
          >
            {exporting
              ? "Preparing export..."
              : `Export ${filteredEntries.length} visible event${filteredEntries.length === 1 ? "" : "s"} as JSON`}
          </button>
          <button
            type="button"
            onClick={() => setShowDevPtt((v) => !v)}
            className="timeline-toolbar-btn"
          >
            {showDevPtt ? "Hide Dev PTT" : "Dev PTT"}
          </button>
        </div>

        {exportError && (
          <div className="timeline-error" role="alert">
            Could not prepare the download. Try exporting again.
          </div>
        )}

        {/* Filter chips */}
        <div className="timeline-filter-row">
          {(["voice", "comms", "actions", "system"] as EventCategory[]).map(
            (cat) => (
              <button
                type="button"
                key={cat}
                onClick={() => toggleFilter(cat)}
                aria-pressed={filters[cat]}
                className={`timeline-filter-chip${filters[cat] ? " active" : ""}`}
              >
                {cat}
              </button>
            ),
          )}
          <span className="timeline-filter-count">
            {filteredEntries.length} event
            {filteredEntries.length !== 1 ? "s" : ""}
          </span>
        </div>

        {/* Dev PTT Controls (collapsible) */}
        {showDevPtt && (
          <div className="timeline-dev-ptt-section">
            <div className="timeline-dev-ptt-label">Dev PTT</div>
            <DevPttControls />
          </div>
        )}
      </div>

      {/* Historical data notice */}
      {historicalCount > 0 && (
        <div className="timeline-historical-notice">
          Showing {historicalCount} historical event
          {historicalCount !== 1 ? "s" : ""} (ToolExecuted + Error only —
          voice/PTT data is live-session only)
        </div>
      )}

      {/* Timeline list */}
      <div
        className="timeline-list"
        onScroll={(e) => {
          const el = e.currentTarget;
          const atBottom =
            el.scrollHeight - el.scrollTop - el.clientHeight < 60;
          setAutoScroll(atBottom);
        }}
      >
        {historicalError && (
          <div className="timeline-error">
            Failed to load historical events: {historicalError}
          </div>
        )}

        {filteredEntries.length === 0 && !loadingHistorical && (
          <div className="timeline-empty">
            {hiddenByCategory ? (
              <>
                Events are hidden by category filters.
                <button
                  type="button"
                  onClick={() =>
                    setFilters({
                      voice: true,
                      comms: true,
                      actions: true,
                      system: true,
                    })
                  }
                >
                  Reset filters
                </button>
              </>
            ) : debouncedSearch ? (
              "No events match your search."
            ) : (
              "No session events yet."
            )}
          </div>
        )}

        {filteredEntries.map((entry) => {
          const isInTrace =
            entry.traceId && (traceGroups.get(entry.traceId)?.length ?? 0) > 1;
          const entryClass = [
            "timeline-entry",
            isInTrace ? "timeline-trace-member timeline-entry--trace" : "",
            entry.isHistorical ? "timeline-entry--historical" : "",
          ]
            .filter(Boolean)
            .join(" ");
          return (
            <div key={entry.id} className={entryClass}>
              {/* Category badge */}
              <span className="timeline-badge">
                {categoryIcon(entry.category)}
              </span>

              {/* Timestamp */}
              <span className="timeline-ts">{formatTime(entry.timestamp)}</span>

              {/* Summary */}
              <span className={`timeline-summary ${kindClass(entry)}`}>
                {entry.summary}
              </span>

              {/* Trace badge */}
              {entry.traceId && (
                <span
                  className="timeline-trace-badge"
                  title={`trace: ${entry.traceId}`}
                >
                  #{entry.traceId.slice(-6)}
                </span>
              )}
            </div>
          );
        })}

        {/* Load more historical */}
        {hasMore && !loadingHistorical && historicalEvents.length > 0 && (
          <div className="timeline-load-more-wrap">
            <button
              type="button"
              onClick={() => loadHistorical(historicalOffset, false)}
              className="timeline-load-more-btn"
            >
              Load more historical events
            </button>
          </div>
        )}

        {loadingHistorical && (
          <div className="timeline-loading">Loading historical events...</div>
        )}

        <div ref={bottomRef} />
      </div>

      {/* Auto-scroll indicator */}
      {!autoScroll && (
        <button
          type="button"
          className="timeline-jump-latest"
          onClick={() => {
            setAutoScroll(true);
            bottomRef.current?.scrollIntoView({ behavior: "smooth" });
          }}
        >
          Jump to latest
        </button>
      )}
    </div>
  );
};
