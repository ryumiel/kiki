import { useEffect, useRef, useState } from "react";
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
  const copyGeneration = useRef(0);
  useEffect(ensureDcsObservation, []);
  function clearCopy() {
    copyGeneration.current++;
    setCopy(null);
  }
  async function copyJson(value: unknown, label: "History" | "Telemetry") {
    const generation = ++copyGeneration.current;
    let feedback: string;
    try {
      await navigator.clipboard.writeText(JSON.stringify(value, null, 2));
      feedback = `${label} copied.`;
    } catch {
      feedback = `Could not copy ${label.toLocaleLowerCase()}.`;
    }
    if (generation === copyGeneration.current) setCopy(feedback);
  }
  return (
    <DcsObservationScreen
      observation={observation}
      copyFeedback={copy}
      onRetry={startDcsObservation}
      onChooseSource={onChooseSource}
      onCopy={copyJson}
      onClearCopy={clearCopy}
    />
  );
}
