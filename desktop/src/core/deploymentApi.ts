import type { BootstrapSnapshot } from "../contracts/BootstrapSnapshot";
import type { ClientSnapshot } from "../contracts/ClientSnapshot";
import type { DeploymentMode } from "../contracts/DeploymentMode";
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
export const selectClientDevice = (kind: "input" | "output", name: string) =>
  invokeCommand<ClientSnapshot>("client_select_device", { kind, name });

export const connectClient = (endpoint: string) =>
  invokeCommand<ClientSnapshot>("client_connect", { endpoint });
