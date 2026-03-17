import { useEffect, useState } from "react";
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
    const handler = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        onClose();
      }
    };
    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  }, [isOpen, onClose]);

  const toggleSection = (key: string) => {
    setExpandedSections((prev) => ({
      ...prev,
      [key]: !prev[key],
    }));
  };

  if (!isOpen) return null;

  const sections = buildSections(snapshotData);

  return (
    <div className="state-viewer-backdrop" onClick={onClose}>
      <div
        className="state-viewer-modal"
        tabIndex={-1}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="state-viewer-header">
          <h2>Core State Inspector</h2>
          <button className="state-viewer-close-btn" onClick={onClose}>
            ×
          </button>
        </div>
        <div className="state-viewer-body">
          {sections.map((section) => (
            <div key={section.key} className="state-section">
              <div
                className="state-section-header"
                onClick={() => toggleSection(section.key)}
              >
                <span className="state-section-title">{section.title}</span>
                <span className="state-section-chevron">
                  {expandedSections[section.key] ? "▼" : "▶"}
                </span>
              </div>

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
        {value.map((item, index) => (
          <li key={index} className="array-item">
            <span className="array-index">{index}:</span>
            <div>
              <ValueRenderer value={item} depth={depth + 1} />
            </div>
          </li>
        ))}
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
