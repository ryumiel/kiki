/** Complete routing header plus dialogue prefix; the runtime owns playback admission. */
export type TowerAction = "clearance" | "clarify" | "complete";
export function streamedTowerDialogue(
  argumentsText: string,
): { text: string; slow: boolean; action: TowerAction } | null {
  const header =
    /^\s*\{\s*"action"\s*:\s*"(clearance|clarify|complete)"\s*,\s*"speaker"\s*:\s*"tower"\s*,\s*"slow"\s*:\s*(true|false)\s*,\s*"context"\s*:\s*""\s*,\s*"dialogue"\s*:\s*"/.exec(
      argumentsText,
    );
  if (!header || argumentsText.length > 16000) return null;
  const raw = argumentsText.slice(header[0].length);
  let end = 0;
  for (let i = 0; i < raw.length; ) {
    const char = raw[i];
    if (char === '"') break;
    if (char.charCodeAt(0) < 32) return null;
    if (char === "\\") {
      if (i + 1 >= raw.length) break;
      if (raw[i + 1] === "u") {
        if (i + 6 > raw.length) break;
        if (!/^[a-fA-F0-9]{4}$/.test(raw.slice(i + 2, i + 6))) return null;
        i += 6;
      } else {
        if (!'"\\/bfnrt'.includes(raw[i + 1])) return null;
        i += 2;
      }
    } else i++;
    end = i;
  }
  try {
    let text = JSON.parse(`"${raw.slice(0, end)}"`) as string;
    if (/[\uD800-\uDBFF]$/.test(text)) text = text.slice(0, -1);
    return text.length <= 1600
      ? { text, slow: header[2] === "true", action: header[1] as TowerAction }
      : null;
  } catch {
    return null;
  }
}
