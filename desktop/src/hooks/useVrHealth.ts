import { useEffect, useRef, useState } from "react";
import { getVrHealth, type VrHealthStatus } from "../core/vrApi";

export interface TimedVrHealth {
  status: VrHealthStatus | null;
  /** Monotonic time at the start of the accepted request. */
  observedAtMs: number | null;
  nowMs: number;
}

const now = () => performance.now();

/** Polls the VR command without allowing late responses to replace newer evidence. */
export function useVrHealth(): TimedVrHealth {
  const [status, setStatus] = useState<VrHealthStatus | null>(null);
  const [observedAtMs, setObservedAtMs] = useState<number | null>(null);
  const [nowMs, setNowMs] = useState(now);
  const completedRequest = useRef(0);
  const nextRequest = useRef(0);

  useEffect(() => {
    let cancelled = false;
    const poll = async () => {
      const request = ++nextRequest.current;
      const startedAt = now();
      try {
        const result = await getVrHealth();
        if (!cancelled && request > completedRequest.current) {
          completedRequest.current = request;
          setStatus(result);
          setObservedAtMs(startedAt);
        }
      } catch {
        if (!cancelled && request > completedRequest.current) {
          completedRequest.current = request;
          setStatus(null);
          setObservedAtMs(null);
        }
      }
    };

    poll();
    const pollId = setInterval(poll, 2_000);
    const clockId = setInterval(() => setNowMs(now()), 250);
    return () => {
      cancelled = true;
      clearInterval(pollId);
      clearInterval(clockId);
    };
  }, []);

  return { status, observedAtMs, nowMs };
}
