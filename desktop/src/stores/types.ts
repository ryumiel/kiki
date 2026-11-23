/** Desktop audio health from UnifiedState and the runtime audio-health event. */
export interface AudioHealthPayload {
  is_running: boolean;
  is_ptt_active: boolean;
  device_name: string | null;
  rms_level?: number;
  capture_active: boolean;
  dropped_drain_chunks?: number;
  dropped_drain_chunks_16k: number;
  error_flag: boolean;
  last_error: string | null;
  mixer_error_flag: boolean;
  mixer_last_error: string | null;
}
