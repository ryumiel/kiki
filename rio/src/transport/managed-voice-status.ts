export type ManagedVoiceState =
  | "starting"
  | "waiting_for_audio"
  | "ready"
  | "openai_auth_required"
  | "grok_key_required"
  | "provider_unavailable";

export function managedVoiceStatus(
  launch: string | undefined,
  provider: string,
  write: (line: string) => void = (line) => process.stdout.write(line),
) {
  if (
    !launch ||
    !/^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/.test(launch) ||
    (provider !== "grok" && provider !== "openai")
  )
    return null;

  let last: ManagedVoiceState | undefined;
  return (state: ManagedVoiceState) => {
    if (last === state) return;
    last = state;
    write(`KIKI_RIO_VOICE ${launch} ${provider} ${state}\n`);
  };
}
