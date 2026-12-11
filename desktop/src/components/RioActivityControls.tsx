import { IonButton } from "@ionic/react";
import { useRef, useState } from "react";
import type { RioActivitySnapshot } from "../contracts/RioActivitySnapshot";
import type { ActivityOperation } from "../core/deploymentApi";

export function RioActivityControls({
  snapshot,
  change,
}: {
  snapshot: RioActivitySnapshot;
  change: (operation: ActivityOperation) => Promise<unknown>;
}) {
  const [target, setTarget] = useState("");
  const [pending, setPending] = useState(false);
  const submitting = useRef(false);
  const selected = snapshot.selection;
  const chosen = snapshot.cores.some((core) => core.core_ref === target)
    ? target
    : "";
  const module =
    snapshot.cores.find((core) => core.core_ref === chosen) ??
    snapshot.cores[0];
  const selectedName =
    selected && "core_ref" in selected
      ? (snapshot.cores.find((core) => core.core_ref === selected.core_ref)
          ?.name ?? selected.activity)
      : "";
  const label =
    selected && "core_ref" in selected
      ? selected.availability === "offline"
        ? selectedName + " · Offline"
        : selected.availability === "unavailable"
          ? selectedName + " · Context unavailable"
          : selectedName + " · Context available"
      : selected?.activity === "flight_training"
        ? "Flight Training"
        : snapshot.unavailable_client_activity === "flight_training"
          ? "Flight Training · Owner unavailable"
          : "General Conversation";

  function send(operation: ActivityOperation) {
    if (submitting.current) return;
    submitting.current = true;
    setPending(true);
    void change(operation).finally(() => {
      submitting.current = false;
      setPending(false);
    });
  }

  return (
    <section className="client-session-controls" aria-label="Rio activity">
      <span aria-live="polite">{label}</span>
      {selected ? (
        <IonButton
          fill="outline"
          disabled={pending}
          onClick={() =>
            send({
              op: "end",
              activity: selected.activity,
              activity_revision: snapshot.activity_revision,
            })
          }
        >
          {"core_ref" in selected
            ? "End " + selectedName + " activity"
            : "End Flight Training activity"}
        </IonButton>
      ) : (
        <>
          {snapshot.cores.length > 0 && (
            <label>
              Module{" "}
              <select
                disabled={pending}
                value={chosen}
                onChange={(event) => setTarget(event.target.value)}
              >
                <option value="">Automatic</option>
                {snapshot.cores.map((core) => (
                  <option key={core.core_ref} value={core.core_ref}>
                    {core.name} ·{" "}
                    {core.availability === "available"
                      ? "Context available"
                      : "Context unavailable"}
                  </option>
                ))}
              </select>
            </label>
          )}
          <IonButton
            fill="outline"
            disabled={pending || snapshot.cores.length === 0}
            onClick={() =>
              send({
                op: "start",
                activity: module?.activity ?? "",
                activity_revision: snapshot.activity_revision,
                ...(chosen ? { target: { core_ref: chosen } } : {}),
              })
            }
          >
            Select {module?.activity ?? "module"} activity
          </IonButton>
          <IonButton
            fill="outline"
            disabled={pending}
            onClick={() =>
              send({
                op: "start",
                activity: "flight_training",
                activity_revision: snapshot.activity_revision,
              })
            }
          >
            Select Flight Training
          </IonButton>
        </>
      )}
    </section>
  );
}
