/** Display the radio-session templates from kiki-speech/addressing_policy.rs.
 * The offline example assumes one recipient. A tuned channel uses its full roster.
 */
export function addressForm(
  recipient: string,
  body: string,
  contact?: { name: string; count: number },
  player?: string | null,
) {
  const sender =
    spokenCallsign(player) ?? (contact ? undefined : "<Your callsign>");
  const onChannel = contact && spokenCallsign(contact.name);
  const single = contact ? contact.count === 1 : recipient !== "Jester";
  if (recipient === "ATC") {
    // Only a sole ATC contact gets role aliases alongside its live callsign.
    const role = /taxi/i.test(body)
      ? "Ground"
      : /^inbound\b/i.test(body)
        ? "Approach"
        : "Tower";
    const address = single ? role : onChannel;
    if (!sender) return { prefix: "", missingSender: true };
    if (!address) return { prefix: "", missingRecipient: true };
    return {
      prefix: `${address}, ${sender},`,
      alternate:
        single && onChannel && onChannel !== role
          ? `${onChannel}, ${sender},`
          : undefined,
    };
  }
  if (recipient === "GroundCrew")
    return { prefix: "Chief", alternate: "Sarge" };
  const examples: Record<string, string> = {
    Jester: "Jester",
    Flight: "Wingman",
    Tanker: "Tanker",
    AWACS: "AWACS",
    Carrier: "Marshal",
    JTAC: "JTAC",
  };
  const address = contact ? onChannel : examples[recipient];
  if (!address) {
    if (contact && !single) return { prefix: "", missingRecipient: true };
    return { prefix: "" };
  }
  return {
    prefix: single ? `[${address}]` : address,
    alternate:
      recipient === "Jester" || !sender ? undefined : `${address}, ${sender},`,
  };
}

// Match normalize_callsign and suffix_to_spoken_tokens in kiki-speech/src/callsign.rs.
function spokenCallsign(value?: string | null) {
  const tokens = value?.toLowerCase().match(/[a-z0-9]+/g) ?? [];
  const base: string[] = [];
  const digits: string[] = [];
  for (const token of tokens) {
    const letters = token.match(/^[a-z]+/)?.[0];
    if (letters) {
      base.push(
        letters === "awacs" || letters === "jtac"
          ? letters.toUpperCase()
          : letters[0].toUpperCase() + letters.slice(1),
      );
      digits.push(...(token.match(/[0-9]/g) ?? []));
    } else if (/^[0-9]+$/.test(token)) {
      digits.push(...token);
    } else if (digits.length === 0) {
      base.push(token);
    }
  }
  if (!base.length) return undefined;
  const words = [
    "Zero",
    "One",
    "Two",
    "Three",
    "Four",
    "Five",
    "Six",
    "Seven",
    "Eight",
    "Nine",
  ];
  return [...base, ...digits.map((digit) => words[Number(digit)])].join(" ");
}
