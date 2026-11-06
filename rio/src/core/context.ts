import type { Binding } from "../contracts/generated-types";

/** Null mission equality is never current authority. */
export function missionMatches(
  a: Binding | null | undefined,
  b: Binding | null | undefined,
): boolean {
  return (
    !!a?.mission_id &&
    !!b?.mission_id &&
    a.core_instance_id === b.core_instance_id &&
    a.generation === b.generation &&
    a.mission_id === b.mission_id
  );
}

export function playerMatches(
  a: Binding | null | undefined,
  b: Binding | null | undefined,
): boolean {
  return (
    !!a &&
    !!b &&
    missionMatches(a, b) &&
    a.player_revision === b.player_revision
  );
}
