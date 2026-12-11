import type { ClientSnapshot } from "../contracts/ClientSnapshot";

type ConversationControls = {
  connecting: boolean;
  pressing: boolean;
  starting: boolean;
  observation?: "paused" | "unavailable";
  canRetryObservation?: boolean;
};

/** Projects accepted observations; does not grant native effect authority. */
export function conversationDisplay(
  client: ClientSnapshot | null,
  bootstrapRestartRequired: boolean,
  eligible: boolean,
  {
    connecting,
    pressing,
    starting,
    observation,
    canRetryObservation,
  }: ConversationControls,
) {
  const mode =
    client?.service_ready &&
    client.authorized &&
    (((client.conversation_mode === "general" ||
      client.conversation_mode === "training") &&
      client.core_applicable === false) ||
      (client.conversation_mode === "dcs" && client.core_applicable === true))
      ? client.conversation_mode
      : null;
  const restartRequired = bootstrapRestartRequired || client?.restart_required;
  const controlsReady =
    eligible &&
    !observation &&
    !!client &&
    !!mode &&
    !connecting &&
    !restartRequired &&
    client.input_ready &&
    client.output_ready;
  const needsGeneralDefinition =
    !!client?.general_definition_required &&
    !!client.operation_active &&
    !client.shared_activity?.selection;
  const canStart =
    controlsReady &&
    (!client?.operation_active || needsGeneralDefinition) &&
    !starting;
  const canTalk =
    controlsReady &&
    !!client?.operation_active &&
    client.provider_ready &&
    !needsGeneralDefinition;
  const transmitting = canTalk && !!client?.ptt_pressed;
  const requesting = canTalk && pressing && !transmitting;
  const status = restartRequired
    ? "Restart required"
    : !client?.service_ready
      ? "Disconnected"
      : !client.authorized
        ? "Authorization unavailable"
        : !client.input_ready || !client.output_ready
          ? "Check devices"
          : transmitting
            ? "Transmitting"
            : client.operation_active
              ? client.provider_ready
                ? "Session active"
                : "Provider unavailable"
              : "Ready to start";
  let controlHint: string;
  if (transmitting) {
    controlHint = "Release to stop transmitting";
  } else if (requesting) {
    controlHint = "Keep holding to start transmitting";
  } else if (canTalk) {
    controlHint = "Hold the button while speaking";
  } else if (restartRequired) {
    controlHint = "Restart Kiki to apply the saved deployment mode.";
  } else if (connecting) {
    controlHint = "Wait for the Rio connection.";
  } else if (observation === "paused") {
    controlHint = "Return to Kiki to resume client state observation.";
  } else if (!eligible) {
    controlHint = "Return to Kiki to use the session controls.";
  } else if (observation === "unavailable") {
    controlHint = canRetryObservation
      ? "Client state unavailable. Select Retry."
      : "Client state unavailable. Check the recovery message above.";
  } else if (!client) {
    controlHint = "Wait for client state.";
  } else if (!client.service_ready) {
    controlHint = "Select Connect / Recover to reach Rio.";
  } else if (!client.authorized) {
    controlHint = "Check Rio authorization, then select Connect / Recover.";
  } else if (!client.input_ready || !client.output_ready) {
    controlHint = "Check input and output devices in Settings.";
  } else if (!mode) {
    controlHint = "Select Connect / Recover to refresh the conversation mode.";
  } else if (needsGeneralDefinition) {
    controlHint = "Select Restore General, then press PTT again.";
  } else if (client.operation_active) {
    controlHint = "Session active. Voice provider unavailable.";
  } else if (canStart) {
    controlHint = "Start a session to use push-to-talk";
  } else {
    controlHint = "Wait for the session to start.";
  }
  const modeLabel =
    mode === "training"
      ? "Training"
      : mode === "general"
        ? "General"
        : mode === "dcs"
          ? "DCS"
          : "Unknown";
  return {
    mode,
    modeLabel,
    sessionGuidance:
      mode === "training"
        ? client?.operation_active
          ? "End discards this training drill."
          : "After Start, hold PTT and say “Begin the drill”."
        : mode === "general"
          ? "General conversation works without DCS or Core."
          : mode === "dcs"
            ? `Core actions are ${client?.core_ready ? "ready" : "unavailable"}.`
            : null,
    restartRequired: !!restartRequired,
    canStart,
    needsGeneralDefinition,
    canTalk,
    transmitting,
    requesting,
    status,
    controlHint,
  };
}
export type ConversationDisplay = ReturnType<typeof conversationDisplay>;
