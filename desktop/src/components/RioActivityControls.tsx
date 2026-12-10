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
  const label =
    selected?.activity === "dcs"
      ? selected.availability === "offline"
        ? "DCS · Core status unavailable"
        : selected.availability === "ready_no_mission"
          ? "DCS · No current mission"
          : "DCS · Mission active"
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
          {selected.activity === "dcs"
            ? "DCS 활동 종료"
            : "End Flight Training activity"}
        </IonButton>
      ) : (
        <>
          {snapshot.cores.length > 0 && (
            <label>
              DCS Core{" "}
              <select
                disabled={pending}
                value={chosen}
                onChange={(event) => setTarget(event.target.value)}
              >
                <option value="">Automatic</option>
                {snapshot.cores.map((core) => (
                  <option key={core.core_ref} value={core.core_ref}>
                    {core.name} ·{" "}
                    {core.availability === "ready_with_mission"
                      ? "Mission active"
                      : "No current mission"}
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
                activity: "dcs",
                activity_revision: snapshot.activity_revision,
                ...(chosen ? { target: { core_ref: chosen } } : {}),
              })
            }
          >
            Select DCS activity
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
