import type { BootstrapSnapshot } from "../contracts/BootstrapSnapshot";
import type { ClientSnapshot } from "../contracts/ClientSnapshot";
import type { DeploymentMode } from "../contracts/DeploymentMode";
import type { NativeOwnedEffectKind } from "../contracts/NativeOwnedEffectKind";
import type { NativeOwnedEffectRequest } from "../contracts/NativeOwnedEffectRequest";
import type { NativeOwnedEffectReservation } from "../contracts/NativeOwnedEffectReservation";
import { invokeCommand } from "./invoke";

export type { BootstrapSnapshot, ClientSnapshot, DeploymentMode };
export const getBootstrap = () =>
  invokeCommand<BootstrapSnapshot>("get_bootstrap");
export const saveMode = (mode: DeploymentMode) =>
  invokeCommand<BootstrapSnapshot>("save_deployment_mode", { mode });
export const getClientSnapshot = () =>
  invokeCommand<ClientSnapshot>("get_client_snapshot");
export const startClient = () => invokeCommand<ClientSnapshot>("client_start");
export const endClient = () => invokeCommand<ClientSnapshot>("client_end");
export const clientPtt = (pressed: boolean) =>
  invokeCommand<ClientSnapshot>("client_ptt", { pressed });
const ownedEffect = <T>(request: NativeOwnedEffectRequest) =>
  invokeCommand<T>("client_owned_effect", { request });
export const reserveOwnedEffect = (effect: NativeOwnedEffectKind) =>
  ownedEffect<NativeOwnedEffectReservation>({ action: "reserve", effect });
export const beginOwnedEffect = (token: string) =>
  ownedEffect<null>({ action: "begin", token });
export const cleanupOwnedEffect = (token: string) =>
  ownedEffect<null>({ action: "cleanup", token });
export const selectClientDevice = (kind: "input" | "output", name: string) =>
  invokeCommand<ClientSnapshot>("client_select_device", { kind, name });

export const connectClient = (endpoint: string) =>
  invokeCommand<ClientSnapshot>("client_connect", { endpoint });
