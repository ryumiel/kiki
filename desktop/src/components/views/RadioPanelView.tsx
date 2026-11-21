import type React from "react";
import { useFlightStore } from "../../stores/flightStore";
import { RadioPanel } from "./RadioPanel";

export { RadioPanel } from "./RadioPanel";

/** Connected legacy radio consumer. */
export const RadioPanelView: React.FC = () => {
  const comms = useFlightStore((s) => s.comms);
  return <RadioPanel comms={comms} />;
};
