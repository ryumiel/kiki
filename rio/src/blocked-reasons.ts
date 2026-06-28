import type { BlockedReason } from "./contracts/index";

/**
 * Maps blocked reasons to specific TTS messages for voice feedback.
 * Handles Core canonical reasons, Rio-internal reasons, and legacy aliases.
 */
export function getBlockedReasonMessage(
  reason:
    | BlockedReason
    | "CORE_UNAVAILABLE"
    | "TIMEOUT"
    | "INTENT_NOT_ALLOWLISTED"
    | "RADIO_NOT_SELECTED"
    | "FREQ_MISMATCH"
    | null
    | undefined,
): string {
  if (!reason) {
    return "Command blocked for unknown reason.";
  }

  switch (reason) {
    case "INTENT_UNKNOWN":
      return "I don't recognize that command.";
    case "RADIO_NOT_ACTIVE":
      return "No radio is active. Press your PTT button.";
    case "RADIO_NOT_TUNED":
      return "No radio is tuned to that recipient's frequency.";
    case "FREQ_NO_RECIPIENT":
      return "No one is listening on this frequency.";
    case "RECIPIENT_MISMATCH":
      return "That command doesn't match the recipient on this frequency.";
    case "WRONG_INPUT":
      return "Wrong input source. Use radio for comms, intercom for Jester.";
    case "GROUND_ONLY":
      return "Ground crew commands only work when on the ground.";
    case "PHASE_BLOCKED":
      return "That command is not available in the current flight phase.";

    case "COOLDOWN_ACTIVE":
      return "Command is on cooldown. Please wait.";
    case "KILL_SWITCH_ENABLED":
      return "Kill switch is enabled. Commands are blocked.";
    case "NOT_IMPLEMENTED":
      return "This command is not yet implemented.";
    case "RECIPIENT_NOT_AVAILABLE":
      return "That recipient is not available.";

    case "INTENT_NOT_ALLOWLISTED":
      return "I don't recognize that command.";
    case "RADIO_NOT_SELECTED":
      return "No radio is active. Press your PTT button.";
    case "FREQ_MISMATCH":
      return "No radio is tuned to that recipient's frequency.";

    case "CORE_UNAVAILABLE":
      return "Core is not connected. Please check the connection.";
    case "TIMEOUT":
      return "Command timed out. Please try again.";

    default:
      return `Command blocked: ${reason}`;
  }
}
