import { useEffect, useState } from "react";
import {
  changeClientActivity,
  getIntegrationActivity,
} from "../core/deploymentApi";
import { normalizeCommandError } from "../core/invoke";
import { showToast } from "../stores/toastStore";
import { RioActivityControls } from "./RioActivityControls";

export function IntegrationRioActivity({ visible }: { visible: boolean }) {
  const [view, setView] =
    useState<Awaited<ReturnType<typeof getIntegrationActivity>>>(null);
  useEffect(() => {
    if (!visible) {
      setView(null);
      return;
    }
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function observe() {
      const latest = await getIntegrationActivity().catch(() => null);
      if (active) {
        setView(latest);
        timer = setTimeout(observe, 1000);
      }
    }
    void observe();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [visible]);

  if (!visible || !view) return null;
  const [epoch, conversation, snapshot] = view;
  return (
    <RioActivityControls
      key={epoch + conversation}
      snapshot={snapshot}
      change={async (operation) => {
        try {
          await changeClientActivity(epoch, conversation, operation);
        } catch (error) {
          showToast("error", normalizeCommandError(error).message);
        }
      }}
    />
  );
}
