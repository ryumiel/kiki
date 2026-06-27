import type { CommsChangedPayload } from "../contracts/CommsChangedPayload";
import type { ConnectivityChangedPayload } from "../contracts/ConnectivityChangedPayload";
import type { FlightContextChangedPayload } from "../contracts/FlightContextChangedPayload";
import { invokeCommand as invoke } from "./invoke";

export async function getConnectivity(): Promise<ConnectivityChangedPayload> {
  return invoke<ConnectivityChangedPayload>("get_connectivity");
}

export async function getComms(): Promise<CommsChangedPayload> {
  return invoke<CommsChangedPayload>("get_comms");
}

export async function getFlightContext(): Promise<FlightContextChangedPayload> {
  return invoke<FlightContextChangedPayload>("get_flight_context");
}
