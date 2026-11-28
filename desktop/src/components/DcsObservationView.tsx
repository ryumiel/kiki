import { useEffect, useState } from "react";
import {
  ensureDcsObservation,
  startDcsObservation,
  useDcsObservation,
} from "../core/dcsObservation";
import { DcsObservationScreen } from "./DcsObservationScreen";

/** Connected owner: document attachment and external effects stay here. */
export function DcsObservationView({
  onChooseSource,
}: {
  onChooseSource?: () => void;
}) {
  const observation = useDcsObservation();
  const [copy, setCopy] = useState<string | null>(null);
  useEffect(ensureDcsObservation, []);
  async function copyJson(value: unknown, label: "History" | "Telemetry") {
    try {
      await navigator.clipboard.writeText(JSON.stringify(value, null, 2));
      setCopy(`${label} copied.`);
    } catch {
      setCopy(`Could not copy ${label.toLocaleLowerCase()}.`);
    }
  }
  return (
    <DcsObservationScreen
      observation={observation}
      copyFeedback={copy}
      onRetry={startDcsObservation}
      onChooseSource={onChooseSource}
      onCopy={copyJson}
      onClearCopy={() => setCopy(null)}
    />
  );
}
