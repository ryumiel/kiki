import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useSessionStore } from "../../stores/sessionStore";
import { getSessionEvents } from "../../core/coreApi";
import type { SessionEventRecord } from "../../core/coreApi";
import type {
  UxEvent,
  RecognitionFinalEvent,
  FallbackEngagedEvent,
  ToolDispatchedEvent,
  ToolCompletedEvent,
  ToolBlockedEvent,
  AmbiguousRecipientEvent,
  AudioBackpressureEvent,
} from "../../types/ux-events";
import type { LogMessage } from "../../lib/transcript-dedup";
import * as pttApi from "../../core/pttApi";
import type { PttTxSlot, PttSlotInfo } from "../../core/pttApi";
import { useUiStore } from "../../stores/uiStore";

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


let _entryId = 0;
function nextId(): string {
  return `tl-${++_entryId}`;
}

// ── Converters: live events → TimelineEntry ───────────────────────────────

function uxEventToEntry(evt: UxEvent): TimelineEntry | null {
  const ts = new Date(evt.observedAt).getTime();
  switch (evt.kind) {
    case "recognition_final": {
      const e = evt as RecognitionFinalEvent;
      return {
        id: nextId(),
        timestamp: ts,
        category: "voice",
        kind: "recognition_final",
        summary: e.intentId
          ? `Matched: ${e.intentId} — "${e.rawTranscript}"`
          : `No match — "${e.rawTranscript}"`,
        isHistorical: false,
        raw: evt,
      };
    }
    case "fallback_engaged": {
      const e = evt as FallbackEngagedEvent;
      return {
        id: nextId(),
        timestamp: ts,
        category: "voice",
        kind: "fallback_engaged",
        summary: `Fallback (${e.recipientClass}): ${e.reason}`,
        isHistorical: false,
        raw: evt,
      };
    }
    case "ambiguous_recipient": {
      return {
        id: nextId(),
        timestamp: ts,
        category: "voice",
        kind: "ambiguous_recipient",
        summary: `Ambiguous recipient — candidates: ${(evt as AmbiguousRecipientEvent).candidates?.join(", ")}`,
        isHistorical: false,
        raw: evt,
      };
    }
    case "tool_dispatched": {
      const e = evt as ToolDispatchedEvent;
      return {
        id: nextId(),
        timestamp: ts,
        category: "actions",
        kind: "tool_dispatched",
        summary: `Dispatched: ${e.intentId}`,
        traceId: e.traceId,
        isHistorical: false,
        raw: evt,
      };
    }
    case "tool_completed": {
      const e = evt as ToolCompletedEvent;
      return {
        id: nextId(),
        timestamp: ts,
        category: "actions",
        kind: "tool_completed",
        summary: `Completed: ${e.intentId}`,
        traceId: e.traceId,
        isHistorical: false,
        raw: evt,
      };
    }
    case "tool_blocked": {
      const e = evt as ToolBlockedEvent;
      return {
        id: nextId(),
        timestamp: ts,
        category: "actions",
        kind: "tool_blocked",
        summary: `Blocked: ${e.intentId} — ${e.blockedReason}`,
        traceId: e.traceId,
        isHistorical: false,
        raw: evt,
      };
    }
    case "audio_backpressure": {
      return {
        id: nextId(),
        timestamp: ts,
        category: "system",
        kind: "audio_backpressure",
        summary: `Audio backpressure — ${(evt as AudioBackpressureEvent).deltaDroppedMs}ms lost`,
        isHistorical: false,
        raw: evt,
      };
    }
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

function historicalToEntry(rec: SessionEventRecord): TimelineEntry {
  const summary =
    rec.kind === "ToolExecuted"
      ? `[Historical] ${rec.executed ? "Executed" : "Blocked"}: ${rec.intent ?? "?"}`
      : `[Historical] Error: ${rec.message ?? ""}`;
  return {
    id: nextId(),
    timestamp: rec.timestamp_ms,
    category: rec.kind === "ToolExecuted" ? "actions" : "system",
    kind: rec.kind,
    summary,
    traceId: rec.trace_id ?? undefined,
    isHistorical: true,
    raw: rec,
  };
}

// ── Category badge ────────────────────────────────────────────────────────────

function categoryIcon(category: EventCategory): string {
  switch (category) {
    case "voice": return "MIC";
    case "comms": return "MSG";
    case "actions": return "ACT";
    case "system": return "SYS";
  }
}

function kindClass(entry: TimelineEntry): string {
  switch (entry.kind) {
    case "tool_completed":
    case "recognition_final": return "ok";
    case "tool_blocked":
    case "fallback_engaged":
    case "audio_backpressure": return "warning";
    case "tool_dispatched": return "info";
    case "Error": return "error";
    default: return "";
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
    pttApi.getPttSlotInfo()
      .then((infos) => { if (!cancelled) setSlotInfos(infos); })
      .catch((e) => console.error("get_ptt_slot_info failed:", e));
    return () => { cancelled = true; };
  }, []);

  return (
    <div className="timeline-dev-ptt">
      {PTT_CHANNELS.map((channel) => {
        const info = slotInfos.find((s) => s.slot === channel);
        const label = info ? `${channel} (${info.label})` : channel;
        const active = devPttOverrides[channel];
        return (
          <button
            key={channel}
            className={`control-btn${active ? " start" : ""}`}
            onClick={() => toggleDevPtt(channel)}
            style={{
              backgroundColor: active ? "#4caf50" : "#333",
              padding: "6px 12px",
              border: "none",
              borderRadius: "4px",
              color: "white",
              cursor: "pointer",
              fontSize: "0.8rem",
            }}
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
  const uxEvents = useSessionStore((s) => s.uxEvents);
  const pttSession = useSessionStore((s) => s.pttSession);
  const partialText = useSessionStore((s) => s.partialText);

  // Historical
  const [historicalEvents, setHistoricalEvents] = useState<SessionEventRecord[]>([]);
  const [historicalOffset, setHistoricalOffset] = useState(0);
  const [hasMore, setHasMore] = useState(true);
  const [loadingHistorical, setLoadingHistorical] = useState(false);
  const [historicalError, setHistoricalError] = useState<string | null>(null);
  const PAGE_SIZE = 50;

  // Filter / search
  const [filters, setFilters] = useState<FilterState>({ voice: true, comms: true, actions: true, system: true });
  const [searchQuery, setSearchQuery] = useState("");
  const [debouncedSearch, setDebouncedSearch] = useState("");
  const searchDebounceRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  // Dev PTT
  const [showDevPtt, setShowDevPtt] = useState(false);

  // Export
  const [exporting, setExporting] = useState(false);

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

  // Load historical events (initial + paginated)
  const loadHistorical = useCallback(async (offset: number, reset: boolean) => {
    setLoadingHistorical(true);
    setHistoricalError(null);
    try {
      const results = await getSessionEvents(
        undefined,
        debouncedSearch || undefined,
        offset,
        PAGE_SIZE,
      );
      setHistoricalEvents((prev) => reset ? results : [...prev, ...results]);
      setHasMore(results.length === PAGE_SIZE);
      setHistoricalOffset(offset + results.length);
    } catch (e) {
      setHistoricalError(String(e));
    } finally {
      setLoadingHistorical(false);
    }
  }, [debouncedSearch]);

  // Reload historical on search change
  useEffect(() => {
    setHistoricalOffset(0);
    setHistoricalEvents([]);
    setHasMore(true);
    loadHistorical(0, true);
  }, [debouncedSearch, loadHistorical]);

  // Convert live ux events to timeline entries
  const liveUxEntries = useMemo<TimelineEntry[]>(() => {
    return uxEvents
      .map(uxEventToEntry)
      .filter((e): e is TimelineEntry => e !== null);
  }, [uxEvents]);

  // Convert messages to timeline entries
  const messageEntries = useMemo<TimelineEntry[]>(() => {
    return messages
      .filter((m) => m.isFinal && !m.isStatus)
      .map(messageToEntry);
  }, [messages]);

  // Convert historical to entries
  const historicalEntries = useMemo<TimelineEntry[]>(() => {
    return historicalEvents.map(historicalToEntry);
  }, [historicalEvents]);

  // Merge and sort all entries
  const allEntries = useMemo<TimelineEntry[]>(() => {
    const merged = [...liveUxEntries, ...messageEntries, ...historicalEntries];
    merged.sort((a, b) => a.timestamp - b.timestamp);
    return merged;
  }, [liveUxEntries, messageEntries, historicalEntries]);

  // Apply category filters and text search
  const filteredEntries = useMemo<TimelineEntry[]>(() => {
    const q = debouncedSearch.toLowerCase();
    return allEntries.filter((entry) => {
      if (!filters[entry.category]) return false;
      if (q && !entry.summary.toLowerCase().includes(q)) return false;
      return true;
    });
  }, [allEntries, filters, debouncedSearch]);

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
  }, [filteredEntries.length, autoScroll]);

  // Export via browser download
  const handleExport = () => {
    if (exporting) return;
    setExporting(true);
    try {
      const json = JSON.stringify(filteredEntries, null, 2);
      const blob = new Blob([json], { type: "application/json" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = `session-timeline-${Date.now()}.json`;
      document.body.appendChild(a);
      a.click();
      document.body.removeChild(a);
      URL.revokeObjectURL(url);
    } catch (e) {
      console.error("Export failed:", e);
    } finally {
      setExporting(false);
    }
  };

  const toggleFilter = (cat: EventCategory) => {
    setFilters((prev) => ({ ...prev, [cat]: !prev[cat] }));
  };

  return (
    <div className="tab-content session-timeline-tab" style={{ display: "flex", flexDirection: "column", height: "100%" }}>

      {/* PTT Status Banner (sticky) */}
      {pttSession.active && (
        <div className="panel timeline-ptt-banner" style={{ flexShrink: 0, marginBottom: 8, background: "var(--accent)", color: "#000", padding: "6px 12px", borderRadius: 4, fontWeight: "bold" }}>
          TRANSMITTING — channel {pttSession.channel ?? "?"}
          {partialText && <span style={{ fontWeight: "normal", marginLeft: 12 }}>"{partialText}"</span>}
        </div>
      )}

      {/* Controls */}
      <div className="panel" style={{ flexShrink: 0, marginBottom: 8, padding: "10px 12px" }}>
        {/* Search */}
        <div style={{ display: "flex", gap: 8, marginBottom: 8, alignItems: "center" }}>
          <input
            type="text"
            placeholder="Search timeline..."
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
            style={{
              flex: 1,
              background: "var(--bg-secondary)",
              border: "1px solid var(--border)",
              borderRadius: 4,
              color: "var(--text-primary)",
              padding: "4px 8px",
              fontSize: "0.85rem",
            }}
          />
          <button
            onClick={handleExport}
            disabled={exporting}
            style={{
              background: "transparent",
              border: "1px solid var(--accent)",
              color: "var(--text-secondary)",
              padding: "4px 10px",
              borderRadius: 4,
              cursor: "pointer",
              fontSize: "0.8rem",
            }}
          >
            {exporting ? "Exporting..." : "Export JSON"}
          </button>
          <button
            onClick={() => setShowDevPtt((v) => !v)}
            style={{
              background: "transparent",
              border: "1px solid var(--accent)",
              color: "var(--text-secondary)",
              padding: "4px 10px",
              borderRadius: 4,
              cursor: "pointer",
              fontSize: "0.8rem",
            }}
          >
            {showDevPtt ? "Hide Dev PTT" : "Dev PTT"}
          </button>
        </div>

        {/* Filter chips */}
        <div style={{ display: "flex", gap: 6 }}>
          {(["voice", "comms", "actions", "system"] as EventCategory[]).map((cat) => (
            <button
              key={cat}
              onClick={() => toggleFilter(cat)}
              style={{
                padding: "3px 10px",
                borderRadius: 12,
                border: "1px solid var(--border)",
                background: filters[cat] ? "var(--accent)" : "transparent",
                color: filters[cat] ? "#000" : "var(--text-secondary)",
                cursor: "pointer",
                fontSize: "0.78rem",
                fontWeight: filters[cat] ? "bold" : "normal",
                textTransform: "capitalize",
              }}
            >
              {cat}
            </button>
          ))}
          <span style={{ marginLeft: "auto", fontSize: "0.75rem", color: "var(--text-secondary)", alignSelf: "center" }}>
            {filteredEntries.length} event{filteredEntries.length !== 1 ? "s" : ""}
          </span>
        </div>

        {/* Dev PTT Controls (collapsible) */}
        {showDevPtt && (
          <div style={{ marginTop: 8, paddingTop: 8, borderTop: "1px solid var(--border)" }}>
            <div style={{ fontSize: "0.8rem", color: "var(--text-secondary)", marginBottom: 4 }}>Dev PTT</div>
            <DevPttControls />
          </div>
        )}
      </div>

      {/* Historical data notice */}
      {historicalEntries.length > 0 && (
        <div style={{ flexShrink: 0, padding: "4px 12px", fontSize: "0.75rem", color: "var(--text-secondary)", borderBottom: "1px solid var(--border)", marginBottom: 4 }}>
          Showing {historicalEntries.length} historical event{historicalEntries.length !== 1 ? "s" : ""} (ToolExecuted + Error only — voice/PTT data is live-session only)
        </div>
      )}

      {/* Timeline list */}
      <div
        className="timeline-list"
        style={{ flex: 1, overflowY: "auto", minHeight: 0 }}
        onScroll={(e) => {
          const el = e.currentTarget;
          const atBottom = el.scrollHeight - el.scrollTop - el.clientHeight < 60;
          setAutoScroll(atBottom);
        }}
      >
        {historicalError && (
          <div style={{ padding: "8px 12px", color: "var(--error, #f44)", fontSize: "0.82rem" }}>
            Failed to load historical events: {historicalError}
          </div>
        )}

        {filteredEntries.length === 0 && !loadingHistorical && (
          <div style={{ padding: "24px 12px", color: "var(--text-secondary)", textAlign: "center", fontSize: "0.9rem" }}>
            {debouncedSearch ? "No events match your search." : "No session events yet."}
          </div>
        )}

        {filteredEntries.map((entry) => {
          const isInTrace = entry.traceId && (traceGroups.get(entry.traceId)?.length ?? 0) > 1;
          return (
            <div
              key={entry.id}
              className={`timeline-entry${isInTrace ? " timeline-trace-member" : ""}`}
              style={{
                display: "flex",
                gap: 8,
                padding: "5px 12px",
                borderBottom: "1px solid var(--border)",
                alignItems: "flex-start",
                opacity: entry.isHistorical ? 0.75 : 1,
                borderLeft: isInTrace ? "3px solid var(--accent)" : "3px solid transparent",
              }}
            >
              {/* Category badge */}
              <span
                style={{
                  flexShrink: 0,
                  fontSize: "0.65rem",
                  fontWeight: "bold",
                  padding: "2px 5px",
                  borderRadius: 3,
                  background: "var(--bg-secondary)",
                  color: "var(--text-secondary)",
                  marginTop: 2,
                  letterSpacing: "0.04em",
                }}
              >
                {categoryIcon(entry.category)}
              </span>

              {/* Timestamp */}
              <span style={{ flexShrink: 0, fontSize: "0.75rem", color: "var(--text-secondary)", marginTop: 2, fontVariantNumeric: "tabular-nums" }}>
                {formatTime(entry.timestamp)}
              </span>

              {/* Summary */}
              <span className={`timeline-summary ${kindClass(entry)}`} style={{ flex: 1, fontSize: "0.85rem", lineHeight: 1.4 }}>
                {entry.summary}
              </span>

              {/* Trace badge */}
              {entry.traceId && (
                <span style={{ flexShrink: 0, fontSize: "0.65rem", color: "var(--text-secondary)", marginTop: 3 }} title={`trace: ${entry.traceId}`}>
                  #{entry.traceId.slice(-6)}
                </span>
              )}
            </div>
          );
        })}

        {/* Load more historical */}
        {hasMore && !loadingHistorical && historicalEvents.length > 0 && (
          <div style={{ padding: "10px", textAlign: "center" }}>
            <button
              onClick={() => loadHistorical(historicalOffset, false)}
              style={{
                background: "transparent",
                border: "1px solid var(--border)",
                color: "var(--text-secondary)",
                padding: "4px 16px",
                borderRadius: 4,
                cursor: "pointer",
                fontSize: "0.8rem",
              }}
            >
              Load more historical events
            </button>
          </div>
        )}

        {loadingHistorical && (
          <div style={{ padding: "8px 12px", color: "var(--text-secondary)", fontSize: "0.8rem" }}>
            Loading historical events...
          </div>
        )}

        <div ref={bottomRef} />
      </div>

      {/* Auto-scroll indicator */}
      {!autoScroll && (
        <div
          style={{ flexShrink: 0, textAlign: "center", padding: "4px", cursor: "pointer", fontSize: "0.75rem", color: "var(--accent)", background: "var(--bg-secondary)" }}
          onClick={() => {
            setAutoScroll(true);
            bottomRef.current?.scrollIntoView({ behavior: "smooth" });
          }}
        >
          Jump to latest
        </div>
      )}
    </div>
  );
};
