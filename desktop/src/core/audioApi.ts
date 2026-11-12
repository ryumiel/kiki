import type { ConfigurationCommit } from "../contracts/ConfigurationCommit";
import { invokeCommand as invoke } from "./invoke";
import { requireConfigurationCommit } from "./settingsHost";

// ── Types ──────────────────────────────────────────────────────────────────

export interface AudioDevice {
  id: string;
  name: string;
  is_default: boolean;
}

export interface AudioCaptureStatus {
  is_running: boolean;
  is_ptt_active: boolean;
  device_name: string | null;
}

// ── Commands ───────────────────────────────────────────────────────────────

export async function getInputDevices(): Promise<AudioDevice[]> {
  return invoke<AudioDevice[]>("get_input_devices");
}

export async function getOutputDevices(): Promise<AudioDevice[]> {
  return invoke<AudioDevice[]>("get_output_devices");
}

export async function getAudioCaptureStatus(): Promise<AudioCaptureStatus> {
  return invoke<AudioCaptureStatus>("get_audio_capture_status");
}

export async function getAudioInputLevel(): Promise<number> {
  return invoke<number>("get_audio_input_level");
}

let captureOperation: Promise<unknown> = Promise.resolve();

async function queueCaptureOperation(
  command: () => Promise<unknown>,
): Promise<void> {
  const operation = captureOperation.then(command);
  captureOperation = operation.catch(() => undefined);
  await operation;
}

export async function startAudioCapture(
  deviceName: string | null,
): Promise<void> {
  await queueCaptureOperation(() =>
    invoke("start_audio_capture", { deviceName }),
  );
}

export async function stopAudioCapture(): Promise<void> {
  await queueCaptureOperation(() => invoke("stop_audio_capture"));
}

export async function playVoiceSample(
  voiceId: string,
  deviceName: string | null,
): Promise<void> {
  await invoke("play_voice_sample", { voiceId, deviceName });
}

let outputSelection: Promise<unknown> = Promise.resolve();

export async function setOutputDevice(deviceName: string): Promise<void> {
  const selection = outputSelection.then(() =>
    invoke("set_output_device", { deviceName }),
  );
  outputSelection = selection.catch(() => undefined);
  await selection;
}

export async function setLaneVolume(
  lane: "rio" | "sfx" | "system",
  volume: number,
): Promise<void> {
  requireConfigurationCommit(
    await invoke<ConfigurationCommit>("set_lane_volume", { lane, volume }),
  );
}
