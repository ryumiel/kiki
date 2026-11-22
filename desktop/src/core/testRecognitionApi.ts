import { invokeCommand as invoke } from "./invoke";

// ── Types ──────────────────────────────────────────────────────────────────

export type RecipientClass =
  | "ATC"
  | "AWACS"
  | "Carrier"
  | "Crew"
  | "Flight"
  | "JTAC"
  | "Tanker";

export interface IntentEntry {
  routing_category?: string | null;
  id: string;
  description: string;
  phrases: string[];
  category: string | null;
  vaicom_slug: string | null;
  triggers: string[] | null;
  cooldown_seconds: number | null;
  recipient_type: string | null;
  parameter_grammar: string[] | null;
}

export interface TestRecognitionResult {
  status: "matched" | "no_match" | "fallback" | "error";
  intent_id: string | null;
  raw_transcript: string | null;
  recipient_class: string;
}

export interface WavFixture {
  name: string;
}

export interface CallabilityEntry {
  id: string;
  kind: "comms" | "jester" | "checklist" | "system";
  recipient_class?: RecipientClass;
  routing_category?: string;
  callable: boolean;
  blocked_reason?: string;
  cooldown_remaining_ms?: number;
}

// ── Commands ───────────────────────────────────────────────────────────────

export async function listRecipientClasses(): Promise<RecipientClass[]> {
  return invoke<RecipientClass[]>("list_recipient_classes");
}

export async function listIntentsForClass(
  recipientClass: RecipientClass,
): Promise<IntentEntry[]> {
  return invoke<IntentEntry[]>("list_intents_for_class", {
    class: recipientClass,
  });
}

export async function listCapabilities(
  recipientClass?: RecipientClass,
): Promise<CallabilityEntry[]> {
  return invoke<CallabilityEntry[]>("list_capabilities", {
    class: recipientClass ?? null,
  });
}

export async function startTestRecognition(
  recipientClass: RecipientClass,
): Promise<void> {
  await invoke("start_test_recognition", { class: recipientClass });
}

export async function stopTestRecognition(): Promise<TestRecognitionResult> {
  return invoke<TestRecognitionResult>("stop_test_recognition");
}

export async function listWavFixtures(
  recipientClass: RecipientClass,
): Promise<WavFixture[]> {
  return invoke<WavFixture[]>("list_wav_fixtures", { class: recipientClass });
}

export async function testRecognitionWithWav(
  recipientClass: RecipientClass,
  fixtureName: string,
): Promise<TestRecognitionResult> {
  return invoke<TestRecognitionResult>("test_recognition_with_wav", {
    class: recipientClass,
    fixtureName,
  });
}
