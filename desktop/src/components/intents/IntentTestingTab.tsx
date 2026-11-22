import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useRef, useState } from "react";
import type {
  IntentEntry,
  RecipientClass,
  TestRecognitionResult,
  WavFixture,
} from "../../core/testRecognitionApi";
import * as testRecognitionApi from "../../core/testRecognitionApi";
import "./IntentTestingTab.css";

// ── Types ──────────────────────────────────────────────────────────────────

interface HistoryEntry extends TestRecognitionResult {
  timestamp: number;
  source: "mic" | "wav";
}

const MAX_HISTORY = 10;

// ── Component ──────────────────────────────────────────────────────────────

export function IntentTestingTab() {
  // Panel A state
  const [classes, setClasses] = useState<RecipientClass[]>([]);
  const [classesLoading, setClassesLoading] = useState(true);
  const [catalogAttempt, setCatalogAttempt] = useState(0);
  const [selectedClass, setSelectedClass] = useState<RecipientClass | null>(
    null,
  );

  // Panel B state
  const [intents, setIntents] = useState<IntentEntry[]>([]);
  const [intentsLoading, setIntentsLoading] = useState(false);
  const [filterText, setFilterText] = useState("");
  const [expandedId, setExpandedId] = useState<string | null>(null);

  // Panel C state
  const [isListening, setIsListening] = useState(false);
  const [partialTranscript, setPartialTranscript] = useState("");
  const [testError, setTestError] = useState<string | null>(null);
  const [resultHistory, setResultHistory] = useState<HistoryEntry[]>([]);

  // Panel D state (WAV fixtures)
  const [wavFixtures, setWavFixtures] = useState<WavFixture[]>([]);
  const [wavFixturesLoading, setWavFixturesLoading] = useState(false);
  const [wavTestingFixture, setWavTestingFixture] = useState<string | null>(
    null,
  );

  // Unlisten ref to clean up event subscription
  const unlistenRef = useRef<(() => void) | null>(null);

  // ── Mount: fetch recipient classes ───────────────────────────────────────

  // biome-ignore lint/correctness/useExhaustiveDependencies: Retrying the catalog starts a fresh request.
  useEffect(() => {
    let cancelled = false;
    testRecognitionApi
      .listRecipientClasses()
      .then((data) => {
        if (!cancelled) {
          setClasses(data);
        }
      })
      .catch((err) => {
        if (!cancelled) {
          console.error("Failed to fetch recipient classes:", err);
        }
      })
      .finally(() => {
        if (!cancelled) setClassesLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [catalogAttempt]);

  // ── Class selection: fetch intents + WAV fixtures ──────────────────────

  const handleClassSelect = useCallback(
    async (cls: RecipientClass) => {
      if (isListening) return;
      setSelectedClass(cls);
      setIntents([]);
      setIntentsLoading(true);
      setExpandedId(null);
      setFilterText("");
      setTestError(null);
      setResultHistory([]);
      setWavFixtures([]);
      setWavFixturesLoading(true);
      try {
        const [intentData, fixtureData] = await Promise.all([
          testRecognitionApi.listIntentsForClass(cls),
          testRecognitionApi.listWavFixtures(cls),
        ]);
        setIntents(intentData);
        setWavFixtures(fixtureData);
      } catch (err) {
        console.error("Failed to fetch intents:", err);
        setTestError(typeof err === "string" ? err : String(err));
      } finally {
        setIntentsLoading(false);
        setWavFixturesLoading(false);
      }
    },
    [isListening],
  );

  // ── Mic test controls ──────────────────────────────────────────────────

  const handleStartTest = useCallback(async () => {
    if (!selectedClass) return;
    setTestError(null);
    setPartialTranscript("");
    try {
      await testRecognitionApi.startTestRecognition(selectedClass);
      setIsListening(true);

      // Subscribe to partial transcript events
      try {
        const unlisten = await listen<string>(
          "test-recognition-partial",
          (event) => {
            setPartialTranscript(event.payload);
          },
        );
        unlistenRef.current = unlisten;
      } catch (listenErr) {
        // listen() failed after backend session started — clean up the orphaned session
        await testRecognitionApi.stopTestRecognition().catch(() => {});
        setIsListening(false);
        throw listenErr;
      }
    } catch (err) {
      setTestError(typeof err === "string" ? err : String(err));
    }
  }, [selectedClass]);

  const handleStopTest = useCallback(async () => {
    // Unsubscribe from partial events first
    if (unlistenRef.current) {
      unlistenRef.current();
      unlistenRef.current = null;
    }

    try {
      const result = await testRecognitionApi.stopTestRecognition();
      setResultHistory((prev) => {
        const entry: HistoryEntry = {
          ...result,
          timestamp: Date.now(),
          source: "mic",
        };
        const updated = [entry, ...prev];
        return updated.slice(0, MAX_HISTORY);
      });
    } catch (err) {
      setTestError(typeof err === "string" ? err : String(err));
    } finally {
      setIsListening(false);
      setPartialTranscript("");
    }
  }, []);

  // ── WAV fixture test ───────────────────────────────────────────────────

  const handleWavTest = useCallback(
    async (fixtureName: string) => {
      if (!selectedClass || isListening || wavTestingFixture) return;
      setTestError(null);
      setWavTestingFixture(fixtureName);
      try {
        const result = await testRecognitionApi.testRecognitionWithWav(
          selectedClass,
          fixtureName,
        );
        setResultHistory((prev) => {
          const entry: HistoryEntry = {
            ...result,
            timestamp: Date.now(),
            source: "wav",
          };
          const updated = [entry, ...prev];
          return updated.slice(0, MAX_HISTORY);
        });
      } catch (err) {
        setTestError(typeof err === "string" ? err : String(err));
      } finally {
        setWavTestingFixture(null);
      }
    },
    [selectedClass, isListening, wavTestingFixture],
  );

  // ── Cleanup on unmount ─────────────────────────────────────────────────

  useEffect(() => {
    return () => {
      if (unlistenRef.current) {
        unlistenRef.current();
        unlistenRef.current = null;
      }
      // Stop any active test session to prevent orphaned audio/recognition
      testRecognitionApi.stopTestRecognition().catch(() => {});
    };
  }, []);

  // ── Derived: filtered intents (rendering logic, not business logic) ────

  const filteredIntents = filterText.trim()
    ? intents.filter(
        (intent) =>
          intent.id.toLowerCase().includes(filterText.toLowerCase()) ||
          intent.description.toLowerCase().includes(filterText.toLowerCase()) ||
          intent.phrases.some((p) =>
            p.toLowerCase().includes(filterText.toLowerCase()),
          ),
      )
    : intents;

  // ── Helpers ────────────────────────────────────────────────────────────

  const formatTime = (ts: number) =>
    new Date(ts).toLocaleTimeString([], {
      hour12: false,
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
    });

  const intentCountForClass = (cls: RecipientClass) =>
    selectedClass === cls ? intents.length : null;

  /** Turn "atc_request_takeoff_24k" into "request takeoff" */
  const formatFixtureName = (name: string) => {
    // Strip class prefix (e.g. "atc_") and "_24k" suffix
    const withoutSuffix = name.replace(/_24k$/, "");
    const underscoreIdx = withoutSuffix.indexOf("_");
    const body =
      underscoreIdx >= 0
        ? withoutSuffix.slice(underscoreIdx + 1)
        : withoutSuffix;
    return body.replace(/_/g, " ");
  };

  // ── Render ─────────────────────────────────────────────────────────────

  if (!classesLoading && classes.length === 0) {
    return (
      <div className="tab-content intent-testing-tab">
        <div className="panel recipient-class-panel">
          <h2>Intent Testing</h2>
          <p role="status">
            The local command catalog has no recipient classes available for
            testing.
          </p>
          <button
            type="button"
            onClick={() => {
              setClassesLoading(true);
              setCatalogAttempt((value) => value + 1);
            }}
          >
            Reload catalog
          </button>
        </div>
      </div>
    );
  }
  return (
    <div className="tab-content intent-testing-tab">
      {/* Panel A: Recipient Class Selector */}
      <div className="panel recipient-class-panel">
        <h2>Recipient Class</h2>
        {classesLoading ? (
          <span className="class-loading">Loading classes...</span>
        ) : (
          <div className="class-button-group">
            {classes.map((cls) => (
              <button
                type="button"
                key={cls}
                className={`class-btn${selectedClass === cls ? " active" : ""}`}
                disabled={isListening}
                onClick={() => handleClassSelect(cls)}
              >
                {cls}
                {selectedClass === cls && intentCountForClass(cls) !== null && (
                  <span className="intent-count-badge">{intents.length}</span>
                )}
              </button>
            ))}
          </div>
        )}
      </div>

      {/* Panel B: Intent Browser */}
      <div className="panel intent-browser-panel">
        <h2>Intent Browser</h2>
        {selectedClass === null ? (
          <p className="placeholder-text">
            Select a recipient class above to browse intents.
          </p>
        ) : intentsLoading ? (
          <p className="placeholder-text">Loading intents...</p>
        ) : (
          <>
            <div className="intent-filter-row">
              <input
                className="intent-filter-input"
                placeholder="Filter by ID, description, or phrase..."
                type="text"
                value={filterText}
                onChange={(e) => setFilterText(e.target.value)}
              />
              <span className="intent-filter-count">
                {filteredIntents.length} / {intents.length}
              </span>
            </div>
            <div className="intent-list">
              {filteredIntents.length === 0 ? (
                <p className="placeholder-text">No intents match the filter.</p>
              ) : (
                filteredIntents.map((intent) => {
                  const isExpanded = expandedId === intent.id;
                  return (
                    <div
                      key={intent.id}
                      className={`intent-item${isExpanded ? " expanded" : ""}`}
                    >
                      <button
                        type="button"
                        className="intent-item-header"
                        onClick={() =>
                          setExpandedId(isExpanded ? null : intent.id)
                        }
                        onKeyDown={(e) => {
                          if (e.key === "Enter" || e.key === " ") {
                            e.preventDefault();
                            setExpandedId(isExpanded ? null : intent.id);
                          }
                        }}
                      >
                        <span className="intent-id">{intent.id}</span>
                        <span className="intent-description">
                          {intent.description}
                        </span>
                        <span className="intent-phrase-count">
                          {intent.phrases.length} phrase
                          {intent.phrases.length !== 1 ? "s" : ""}
                        </span>
                        <span className="intent-expand-arrow">&#9660;</span>
                      </button>
                      {isExpanded && (
                        <div className="intent-phrases-list">
                          {intent.phrases.map((phrase) => (
                            <span key={phrase} className="intent-phrase">
                              {phrase}
                            </span>
                          ))}
                        </div>
                      )}
                    </div>
                  );
                })
              )}
            </div>
          </>
        )}
      </div>

      {/* Panel C: Recognition Test */}
      <div className="panel recognition-test-panel">
        <h2>Recognition Test</h2>
        <p>
          Start Test records a microphone sample to preview the recognized
          intent. Live DCS commands use push-to-talk.
        </p>

        <div className="test-controls-row">
          {!isListening ? (
            <button
              type="button"
              className="test-toggle-btn start-test"
              disabled={selectedClass === null}
              onClick={handleStartTest}
            >
              Start Test
            </button>
          ) : (
            <button
              type="button"
              className="test-toggle-btn stop-test"
              onClick={handleStopTest}
            >
              Stop Test
            </button>
          )}
          {isListening && (
            <div className="test-status-indicator">
              <span className="test-dot" />
              <span className="test-listening-text">
                Listening for speech...
              </span>
            </div>
          )}
        </div>

        {testError && <div className="test-error-box">Error: {testError}</div>}

        <div className="partial-transcript-box">
          <div className="partial-transcript-label">Partial Transcript</div>
          {partialTranscript ? (
            <div className="partial-transcript-text">{partialTranscript}</div>
          ) : (
            <div className="partial-transcript-text empty">
              {isListening ? "Waiting for speech..." : "\u2014"}
            </div>
          )}
        </div>

        {/* WAV Fixture Testing */}
        {selectedClass !== null && wavFixtures.length > 0 && (
          <div className="wav-fixture-section">
            <div className="wav-fixture-label">
              WAV Fixtures ({wavFixtures.length})
            </div>
            <div className="wav-fixture-list">
              {wavFixtures.map((fixture) => (
                <button
                  type="button"
                  key={fixture.name}
                  className={`wav-fixture-btn${wavTestingFixture === fixture.name ? " testing" : ""}`}
                  disabled={isListening || wavTestingFixture !== null}
                  onClick={() => handleWavTest(fixture.name)}
                >
                  <span className="wav-fixture-phrase">
                    {formatFixtureName(fixture.name)}
                  </span>
                  {wavTestingFixture === fixture.name && (
                    <span className="wav-fixture-spinner" />
                  )}
                </button>
              ))}
            </div>
          </div>
        )}
        {selectedClass !== null &&
          !wavFixturesLoading &&
          wavFixtures.length === 0 && (
            <div className="wav-fixture-section">
              <div className="wav-fixture-label">WAV Fixtures</div>
              <p className="placeholder-text wav-fixture-empty">
                No WAV fixtures found for {selectedClass}. Run
                generate_phrases.ps1 to create them.
              </p>
            </div>
          )}

        <div className="result-history-label">
          Result History (last {MAX_HISTORY})
        </div>
        <div className="result-history-list">
          {resultHistory.length === 0 ? (
            <div className="result-history-empty">No test results yet.</div>
          ) : (
            resultHistory.map((entry) => (
              <div key={entry.timestamp} className="result-history-entry">
                <span className={`result-status-badge ${entry.status}`}>
                  {entry.status === "no_match" ? "no match" : entry.status}
                </span>
                <span className={`result-source-badge ${entry.source}`}>
                  {entry.source === "wav" ? "WAV" : "MIC"}
                </span>
                <div className="result-entry-body">
                  {entry.intent_id && (
                    <span className="result-intent-id">{entry.intent_id}</span>
                  )}
                  {entry.raw_transcript && (
                    <span className="result-transcript">
                      &ldquo;{entry.raw_transcript}&rdquo;
                    </span>
                  )}
                  {!entry.intent_id && !entry.raw_transcript && (
                    <span className="result-transcript">(no data)</span>
                  )}
                </div>
                <span className="result-timestamp">
                  {formatTime(entry.timestamp)}
                </span>
              </div>
            ))
          )}
        </div>
      </div>
    </div>
  );
}
