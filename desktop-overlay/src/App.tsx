import { useEffect, useState } from "react";
import Subtitle from "./components/Subtitle";
import CommCard from "./components/CommCard";
import Checklist from "./components/Checklist";
import Warning from "./components/Warning";

type SubtitlePayload = { kind: "subtitle"; text: string; severity?: string };
type CommCardPayload = {
  kind: "comms_card";
  intent: string;
  status: string;
  correctedLine?: string;
  blockedReason?: string;
};
type ChecklistPayload = {
  kind: "checklist";
  title: string;
  status: string;
  currentStep: string;
  nextStep?: string;
};
type WarningPayload = { kind: "warning"; text: string; priority: string };

type OverlayPayload = SubtitlePayload | CommCardPayload | ChecklistPayload | WarningPayload;

declare global {
  interface Window {
    jarvis?: {
      onOverlayPayload: (callback: (payload: OverlayPayload) => void) => void;
      onCoreStatus: (callback: (status: { connected: boolean }) => void) => void;
    };
  }
}

function App() {
  const [subtitle, setSubtitle] = useState<SubtitlePayload | null>(null);
  const [commCard, setCommCard] = useState<CommCardPayload | null>(null);
  const [checklist, setChecklist] = useState<ChecklistPayload | null>(null);
  const [warning, setWarning] = useState<WarningPayload | null>(null);
  const [connected, setConnected] = useState(false);

  useEffect(() => {
    if (window.jarvis) {
      window.jarvis.onOverlayPayload((payload) => {
        switch (payload.kind) {
          case "subtitle":
            setSubtitle(payload);
            setTimeout(() => setSubtitle(null), 3000);
            break;
          case "comms_card":
            setCommCard(payload);
            setTimeout(() => setCommCard(null), 5000);
            break;
          case "checklist":
            setChecklist(payload);
            if (payload.status === "completed") {
              setTimeout(() => setChecklist(null), 2000);
            }
            break;
          case "warning":
            setWarning(payload);
            setTimeout(() => setWarning(null), 2000);
            break;
        }
      });

      window.jarvis.onCoreStatus((status) => {
        setConnected(status.connected);
      });
    }
  }, []);

  return (
    <div className="overlay-container">
      {!connected && <div className="connection-status">Disconnected</div>}
      {warning && <Warning text={warning.text} priority={warning.priority} />}
      {checklist && (
        <Checklist
          title={checklist.title}
          status={checklist.status}
          currentStep={checklist.currentStep}
          nextStep={checklist.nextStep}
        />
      )}
      {commCard && (
        <CommCard
          intent={commCard.intent}
          status={commCard.status}
          correctedLine={commCard.correctedLine}
          blockedReason={commCard.blockedReason}
        />
      )}
      {subtitle && <Subtitle text={subtitle.text} severity={subtitle.severity} />}
    </div>
  );
}

export default App;
