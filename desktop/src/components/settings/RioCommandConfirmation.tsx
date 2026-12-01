import { IonButton, IonItem, IonToggle } from "@ionic/react";
import { useEffect, useState } from "react";
import { commandConfirmationDefault } from "../../core/deploymentApi";

export function RioCommandConfirmation({ epoch }: { epoch: string }) {
  const [available, setAvailable] = useState(false);
  const [value, setValue] = useState<boolean>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);

  useEffect(() => {
    let active = true;
    void (async () => {
      if (
        !(await commandConfirmationDefault(epoch, {
          action: "availability",
        })) ||
        !active
      )
        return;
      setAvailable(true);
      setBusy(true);
      try {
        const current = await commandConfirmationDefault(epoch, {
          action: "get",
        });
        if (active) setValue(current);
      } catch {
        if (active) setError(true);
      } finally {
        if (active) setBusy(false);
      }
    })().catch(() => {});
    return () => {
      active = false;
    };
  }, [epoch]);

  async function update(next?: boolean) {
    if (busy) return;
    setBusy(true);
    setError(false);
    try {
      setValue(
        await commandConfirmationDefault(
          epoch,
          next === undefined
            ? { action: "get" }
            : { action: "set", value: next },
        ),
      );
    } catch {
      setValue(undefined);
      setError(true);
    } finally {
      setBusy(false);
    }
  }

  if (!available) return null;
  return (
    <section aria-label="Rio settings">
      <h2>Rio settings</h2>
      {value !== undefined && (
        <IonItem>
          <IonToggle
            checked={value}
            disabled={busy}
            onIonChange={(event) => {
              if (value !== undefined && event.detail.checked !== value) {
                void update(event.detail.checked);
              }
            }}
          >
            Confirm before running saved commands by default
          </IonToggle>
        </IonItem>
      )}
      {busy && <p role="status">Waiting for Rio…</p>}
      {error && (
        <>
          <p role="alert">Rio could not confirm the setting.</p>
          <IonButton onClick={() => void update()}>
            Read current value
          </IonButton>
        </>
      )}
    </section>
  );
}
