export interface ServiceProvider {
  callsign: string;
  frequency_hz: number;
  modulation: "AM" | "FM";
  unit_id: number;
}

export interface CarrierInfo {
  callsign: string;
  unit_id: number;
  position?: { x: number; y: number; z: number };
  heading: number;
  type_name: string;
}

export interface MissionContext {
  tankers: ServiceProvider[];
  awacs: ServiceProvider[];
  atc: ServiceProvider[];
  fac: ServiceProvider[];
  carriers: CarrierInfo[];
  lastUpdated?: Date;
}

export function createEmptyContext(): MissionContext {
  return {
    tankers: [],
    awacs: [],
    atc: [],
    fac: [],
    carriers: [],
  };
}

export function findRecipient(
  context: MissionContext,
  callsign: string,
): ServiceProvider | undefined {
  const normalized = callsign.toLowerCase();
  const allProviders = [
    ...context.tankers,
    ...context.awacs,
    ...context.atc,
    ...context.fac,
  ];
  return allProviders.find((p) =>
    p.callsign.toLowerCase().includes(normalized),
  );
}

export function isRecipientAvailable(
  context: MissionContext,
  callsign: string,
): boolean {
  return findRecipient(context, callsign) !== undefined;
}

export function getRecipientFrequency(
  context: MissionContext,
  callsign: string,
): number | undefined {
  return findRecipient(context, callsign)?.frequency_hz;
}

export function findCarrier(
  context: MissionContext,
  callsign: string,
): CarrierInfo | undefined {
  const normalized = callsign.toLowerCase();
  return context.carriers.find((c) =>
    c.callsign.toLowerCase().includes(normalized),
  );
}

export interface ResolvedSlots {
  recipient?: string;
  frequency?: number;
  inferred?: boolean;
}

export function resolveSlots(
  context: MissionContext,
  category: "tanker" | "awacs" | "atc" | "carrier" | "wingman",
  transcript: string,
): ResolvedSlots {
  const slots: ResolvedSlots = {};

  const knownRecipient = extractRecipientFromTranscript(transcript, context);
  if (knownRecipient) {
    slots.recipient = knownRecipient.callsign;
    slots.frequency = knownRecipient.frequency_hz;
    return slots;
  }

  if (category === "tanker" && context.tankers.length === 1) {
    const tanker = context.tankers[0];
    slots.recipient = tanker.callsign;
    slots.frequency = tanker.frequency_hz;
    slots.inferred = true;
  } else if (category === "awacs" && context.awacs.length === 1) {
    const awacs = context.awacs[0];
    slots.recipient = awacs.callsign;
    slots.frequency = awacs.frequency_hz;
    slots.inferred = true;
  } else if (category === "carrier" && context.carriers.length === 1) {
    slots.recipient = context.carriers[0].callsign;
    slots.inferred = true;
  }

  return slots;
}

function extractRecipientFromTranscript(
  transcript: string,
  context: MissionContext,
): ServiceProvider | undefined {
  const normalized = transcript.toLowerCase();

  const allProviders = [
    ...context.tankers,
    ...context.awacs,
    ...context.atc,
    ...context.fac,
  ];

  for (const provider of allProviders) {
    if (normalized.includes(provider.callsign.toLowerCase())) {
      return provider;
    }
  }

  return undefined;
}

export function formatFrequencyMhz(frequencyHz: number): string {
  return (frequencyHz / 1_000_000).toFixed(3);
}
