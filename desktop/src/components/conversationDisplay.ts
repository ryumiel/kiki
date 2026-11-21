import type { ClientSnapshot } from "../contracts/ClientSnapshot";

/** Projects accepted observations; does not grant native effect authority. */
export function conversationDisplay(
  client: ClientSnapshot | null,
  bootstrapRestartRequired: boolean,
  eligible: boolean,
  connecting: boolean,
  pressing: boolean,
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
  const canStart =
    eligible &&
    !!client &&
    !!mode &&
    !connecting &&
    !restartRequired &&
    client.service_ready &&
    client.authorized &&
    client.input_ready &&
    client.output_ready;
  const canTalk =
    canStart && !!client?.operation_active && client.provider_ready;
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
    restartRequired: !!restartRequired,
    canStart,
    canTalk,
    transmitting,
    requesting,
    status,
  };
}
export type ConversationDisplay = ReturnType<typeof conversationDisplay>;
