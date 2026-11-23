import { useEffect, useRef, useState } from "react";
import "./StateViewerModal.css";
import { buildSections } from "../lib/state-viewer-utils";

interface StateViewerModalProps {
  isOpen: boolean;
  onClose: () => void;
  data: Record<string, unknown> | null;
}

export function StateViewerModal({
  isOpen,
  onClose,
  data,
}: StateViewerModalProps) {
  const [snapshotData, setSnapshotData] = useState<Record<
    string,
    unknown
  > | null>(null);
  const [expandedSections, setExpandedSections] = useState<
    Record<string, boolean>
  >({});
  const modalRef = useRef<HTMLDivElement>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;

  useEffect(() => {
    if (isOpen && data) {
      setSnapshotData(JSON.parse(JSON.stringify(data)));

      setExpandedSections({
        status: true,
        snapshot: true,
      });
    }
  }, [isOpen, data]);

  useEffect(() => {
    if (!isOpen) return;
    const opener =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
    const modal = modalRef.current;
    modal?.focus();
    const handler = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        closeRef.current();
      } else if (e.key === "Tab" && modal) {
        const buttons = Array.from(
          modal.querySelectorAll<HTMLButtonElement>("button:not(:disabled)"),
        );
        if (buttons.length === 0) {
          e.preventDefault();
          modal.focus();
        } else if (
          e.shiftKey &&
          (document.activeElement === buttons[0] ||
            document.activeElement === modal ||
            !modal.contains(document.activeElement))
        ) {
          e.preventDefault();
          buttons[buttons.length - 1].focus();
        } else if (
          !e.shiftKey &&
          (document.activeElement === buttons[buttons.length - 1] ||
            !modal.contains(document.activeElement))
        ) {
          e.preventDefault();
          buttons[0].focus();
        }
      }
    };
    window.addEventListener("keydown", handler);
    return () => {
      window.removeEventListener("keydown", handler);
      opener?.focus();
    };
  }, [isOpen]);

  const toggleSection = (key: string) => {
    setExpandedSections((prev) => ({
      ...prev,
      [key]: !prev[key],
    }));
  };

  if (!isOpen) return null;

  const sections = buildSections(snapshotData);

  return (
    <div className="state-viewer-backdrop">
      <button
        type="button"
        aria-hidden="true"
        tabIndex={-1}
        onClick={onClose}
        style={{
          position: "absolute",
          inset: 0,
          border: "none",
          background: "transparent",
          padding: 0,
          cursor: "default",
        }}
      />
      <div
        ref={modalRef}
        className="state-viewer-modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="state-viewer-title"
        tabIndex={-1}
        style={{ zIndex: 1 }}
      >
        <div className="state-viewer-header">
          <h2 id="state-viewer-title">Core State Inspector</h2>
          <button
            type="button"
            className="state-viewer-close-btn"
            aria-label="Close state viewer"
            onClick={onClose}
          >
            ×
          </button>
        </div>
        <div className="state-viewer-body">
          {sections.map((section) => (
            <div key={section.key} className="state-section">
              <button
                type="button"
                className="state-section-header"
                aria-expanded={!!expandedSections[section.key]}
                onClick={() => toggleSection(section.key)}
              >
                <span className="state-section-title">{section.title}</span>
                <span className="state-section-chevron" aria-hidden="true">
                  {expandedSections[section.key] ? "▼" : "▶"}
                </span>
              </button>

              {expandedSections[section.key] && (
                <div className="state-section-content">
                  <ValueRenderer value={section.value} depth={0} />
                </div>
              )}
            </div>
          ))}
          {sections.length === 0 && (
            <div
              style={{
                padding: "20px",
                textAlign: "center",
                color: "var(--text-secondary)",
              }}
            >
              No state data available
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

interface ValueRendererProps {
  value: unknown;
  depth: number;
}

function ValueRenderer({ value, depth }: ValueRendererProps) {
  if (depth > 4)
    return <span className="state-value string">... (max depth)</span>;

  if (value === null || value === undefined) {
    return <span className="state-value null">—</span>;
  }

  if (typeof value === "boolean") {
    return (
      <span className={`state-value boolean-${value}`}>
        {value ? "true" : "false"}
      </span>
    );
  }

  if (typeof value === "number") {
    return <span className="state-value number">{value.toLocaleString()}</span>;
  }

  if (typeof value === "string") {
    return <span className="state-value string">{value}</span>;
  }

  if (Array.isArray(value)) {
    if (value.length === 0) return <span className="state-value null">[]</span>;
    return (
      <ul className="array-list">
        {value.map((item, index) => {
          const key =
            typeof item === "object" && item !== null
              ? JSON.stringify(item)
              : String(item);
          return (
            <li key={key} className="array-item">
              <span className="array-index">{index}:</span>
              <div>
                <ValueRenderer value={item} depth={depth + 1} />
              </div>
            </li>
          );
        })}
      </ul>
    );
  }

  if (typeof value === "object") {
    const entries = Object.entries(value as Record<string, unknown>);
    if (entries.length === 0)
      return <span className="state-value null">{"{}"}</span>;

    return (
      <div className="nested-object">
        {entries.map(([k, v]) => (
          <div key={k} className="nested-item state-value-grid">
            <span className="state-key">{k}:</span>
            <ValueRenderer value={v} depth={depth + 1} />
          </div>
        ))}
      </div>
    );
  }

  return <span className="state-value">{String(value)}</span>;
}
