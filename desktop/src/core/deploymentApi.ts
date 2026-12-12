import type { BootstrapSnapshot } from "../contracts/BootstrapSnapshot";
import type { ClientSnapshot } from "../contracts/ClientSnapshot";
import type { ConfirmationOperation } from "../contracts/ConfirmationOperation";
import type { DeploymentMode } from "../contracts/DeploymentMode";
import type { MarkdownInspectorAction } from "../contracts/MarkdownInspectorAction";
import type { MarkdownInspectorView } from "../contracts/MarkdownInspectorView";
import type { NativeOwnedEffectKind } from "../contracts/NativeOwnedEffectKind";
import type { NativeOwnedEffectRequest } from "../contracts/NativeOwnedEffectRequest";
import type { NativeOwnedEffectReservation } from "../contracts/NativeOwnedEffectReservation";
import type {
  Request as CharacterRequest,
  CharacterState,
} from "./characterReceiver";
import { integrationTargetChanged } from "./dcsObservation";
import { invokeCommand } from "./invoke";

export type { BootstrapSnapshot, ClientSnapshot, DeploymentMode };
export const getBootstrap = () =>
  invokeCommand<BootstrapSnapshot>("get_bootstrap");
export const saveMode = (mode: DeploymentMode) =>
  invokeCommand<BootstrapSnapshot>("save_deployment_mode", { mode });
export const startClient = () => invokeCommand<ClientSnapshot>("client_start");
export const restoreGeneral = (epoch: string, generation: number) =>
  invokeCommand<ClientSnapshot>("client_start", {
    restore: [epoch, generation],
  });
export const endClient = () => invokeCommand<ClientSnapshot>("client_end");
export const markdownInspector = (
  epoch: string,
  conversationId: string,
  action: MarkdownInspectorAction,
) =>
  invokeCommand<MarkdownInspectorView>("client_markdown_inspector", {
    epoch,
    conversationId,
    action,
  });
export const restartClientConversation = (
  epoch: string,
  conversationId: string,
) =>
  invokeCommand<ClientSnapshot>("client_restart_conversation", {
    epoch,
    conversationId,
  });
export const characterRequest = (
  epoch: string,
  conversationId: string,
  request: CharacterRequest,
) =>
  invokeCommand<CharacterState>("client_character", {
    epoch,
    conversationId,
    request,
  });
export const clientPtt = (pressed: boolean) =>
  invokeCommand<ClientSnapshot>("client_ptt", { pressed });
export const selectClientVoice = (epoch: string, conversationId: string) =>
  invokeCommand<ClientSnapshot>("client_select_voice", {
    epoch,
    conversationId,
  });
export type ActivityOperation =
  | { op: "list" }
  | {
      op: "start" | "end";
      activity: string;
      activity_revision: string;
      target?: { core_ref: string };
    };
export const changeClientActivity = (
  epoch: string,
  conversationId: string,
  operation: ActivityOperation,
) =>
  invokeCommand<NonNullable<ClientSnapshot["shared_activity"]>>(
    "client_activity",
    { epoch, conversationId, operation },
  );
export const getIntegrationActivity = () =>
  invokeCommand<
    [string, string, NonNullable<ClientSnapshot["shared_activity"]>] | null
  >("get_integration_activity");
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

export const connectClient = (endpoint: string, foregroundActivity?: string) =>
  invokeCommand<ClientSnapshot>(
    "client_connect",
    foregroundActivity === undefined
      ? { endpoint }
      : { endpoint, foregroundActivity },
  );
export const commandConfirmationDefault = (
  epoch: string,
  operation: ConfirmationOperation,
) =>
  invokeCommand<boolean>("client_command_confirmation_default", {
    epoch,
    operation,
  });

export const getClientForegroundActivity = () =>
  invokeCommand<string | null>("client_foreground_activity");
export type RioHost = { name: string; address: string };
export const discoverRioHosts = () =>
  invokeCommand<RioHost[]>("discover_rio_hosts");
export const pairProtectedRio = (endpoint: string) =>
  invokeCommand<string | null>("client_pair_protected_rio", { endpoint });
export const enableClientAudio = (attachmentId: string) =>
  invokeCommand<ClientSnapshot>("client_enable_audio", { attachmentId });

export const selectLocalIntegrationTarget = (session: string) =>
  invokeCommand<{ selected: boolean; changed: boolean }>(
    "select_local_integration_target",
    { session },
  ).then((result) => {
    if (result.changed)
      window.dispatchEvent(new Event(integrationTargetChanged));
    return result;
  });
export const restartIntegrationRuntime = () =>
  invokeCommand<void>("start_core");

export type FrontendView = "native" | "observation";
export const getFrontendPreferences = () =>
  invokeCommand<{ last_view: FrontendView | null }>("get_frontend_selection");
export const saveFrontendView = (view: FrontendView) =>
  invokeCommand<void>("save_frontend_view", { view });

export const openFrontendSettings = (
  viewGeneration: number,
  presentationRevision: number,
) =>
  invokeCommand<string>("open_frontend_settings", {
    viewGeneration,
    presentationRevision,
  });
export const closeFrontendSettings = (session: string) =>
  invokeCommand<void>("close_frontend_settings", { session });
