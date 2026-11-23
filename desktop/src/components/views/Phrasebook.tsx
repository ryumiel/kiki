import { useEffect, useState } from "react";
import type { CommsChangedPayload } from "../../contracts/CommsChangedPayload";
import {
  type CallabilityEntry,
  type IntentEntry,
  listCapabilities,
  listIntentsForClass,
  listRecipientClasses,
  type RecipientClass,
} from "../../core/testRecognitionApi";

import { addressForm } from "./phrasebookAddress";
import "./Phrasebook.css";

type CatalogGroup = {
  recipient: RecipientClass;
  intents: IntentEntry[] | null;
};

type RadioRoster = Pick<
  CommsChangedPayload,
  "player" | "radios" | "recipients"
>;

type ChannelMatch = {
  radio: string;
  radioKey: string;
  contact: string;
  contactKey: string;
  count: number;
};

// Optional recipients belong in the expanded examples. Use a concrete example
// callsign in catalog mode so the primary line can be read aloud.
function spokenPrefix(prefix: string) {
  return prefix.startsWith("[")
    ? ""
    : prefix.replace("<Your callsign>", "Enfield One One");
}

function recipientsOnTunedRadios(comms: RadioRoster | null) {
  const byRoute = new Map<string, Map<string, ChannelMatch>>();

  if (!comms) return byRoute;
  const ownIds = new Set<number>();
  const ownNames = new Set<string>();
  const normalize = (value: string) =>
    value.toLowerCase().replace(/[\s-]+/g, "");
  function rememberPlayer(id?: number | null, callsign?: string | null) {
    if (id && id > 0) ownIds.add(id);
    if (callsign?.trim()) ownNames.add(normalize(callsign));
  }
  rememberPlayer(comms.player.unit_id, comms.player.callsign);
  for (const [category, contacts] of Object.entries(comms.recipients)) {
    if (category.toLowerCase() === "player") {
      for (const contact of contacts ?? [])
        rememberPlayer(contact.id_, contact.callsign);
    }
  }
  for (const radio of comms.radios) {
    if (radio.intercom) {
      const radioKey = JSON.stringify([
        radio.device_id,
        radio.name,
        "intercom",
      ]);
      for (const [route, contact] of [
        ["jester", "Jester"],
        ["ground", "Ground Crew"],
      ]) {
        const labels = byRoute.get(route) ?? new Map();
        labels.set(radioKey, {
          radioKey,
          radio: radio.name,
          contactKey: route,
          contact,
          count: 2,
        });
        byRoute.set(route, labels);
      }
      continue;
    }
    if (!(radio.frequency_mhz > 0)) continue;
    const khz = Math.round(radio.frequency_mhz * 1000);
    // Count the entire on-frequency roster before applying presentation filters.
    const matchesFrequency = (f?: number | null) =>
      f != null && f > 0 && Math.round(f * 1000) === khz;
    const count = Object.values(comms.recipients)
      .flatMap((list) => list ?? [])
      .filter(
        (c) =>
          c.id_ !== comms.player.unit_id &&
          [c.freq, ...(c.altfreq ?? [])].some(matchesFrequency),
      ).length;
    for (const [category, contacts] of Object.entries(comms.recipients)) {
      // Flight is the VAICOM roster name for the wingman routing category.
      const name = category.toLowerCase();
      const route = name === "flight" ? "wingman" : name;
      if (["player", "allies", "crew", "ground", "jester"].includes(route))
        continue;
      for (const contact of contacts ?? []) {
        const knownId = contact.id_ > 0 && ownIds.size > 0;
        if (
          knownId
            ? ownIds.has(contact.id_)
            : ownNames.has(normalize(contact.callsign))
        )
          continue;
        const frequencies = [contact.freq, ...(contact.altfreq ?? [])];
        if (
          !frequencies.some(
            (f) => f != null && f > 0 && Math.round(f * 1000) === khz,
          )
        )
          continue;
        const labels = byRoute.get(route) ?? new Map();
        const radioKey = JSON.stringify([radio.device_id, radio.name, khz]);
        const contactKey = String(
          contact.id_ > 0 ? contact.id_ : normalize(contact.callsign),
        );
        labels.set(JSON.stringify([radioKey, contactKey]), {
          radioKey,
          contactKey,
          radio: `${radio.name} · ${radio.frequency_mhz.toFixed(3)} MHz`,
          contact: contact.callsign,
          count,
        });
        byRoute.set(route, labels);
      }
    }
  }
  return byRoute;
}

export function Phrasebook({
  connected = false,
  comms = null,
}: {
  connected?: boolean;
  comms?: RadioRoster | null;
}) {
  const [groups, setGroups] = useState<CatalogGroup[] | null>(null);
  const [failed, setFailed] = useState(false);
  const [reload, setReload] = useState(0);
  const [browseOpen, setBrowseOpen] = useState<Set<string>>(new Set());
  function toggleBrowse(key: string) {
    setBrowseOpen((previous) => {
      const next = new Set(previous);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  }
  const [query, setQuery] = useState("");
  const [recipient, setRecipient] = useState("");
  const [tunedOnly, setTunedOnly] = useState(false);
  const [snapshot, setSnapshot] = useState<CallabilityEntry[] | null>(null);

  useEffect(() => {
    setSnapshot(null);
    if (!connected) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    async function refresh() {
      try {
        const entries = await listCapabilities();
        if (active) setSnapshot(entries);
      } catch {
        if (active) setSnapshot(null);
      } finally {
        if (active) timer = setTimeout(refresh, 2000);
      }
    }
    void refresh();
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [connected]);

  // biome-ignore lint/correctness/useExhaustiveDependencies: Retry starts a new catalog read.
  useEffect(() => {
    let current = true;
    async function load() {
      setGroups(null);
      setFailed(false);
      try {
        const classes = await listRecipientClasses();
        const loaded = await Promise.all(
          classes.map(async (recipient) => {
            try {
              return {
                recipient,
                intents: await listIntentsForClass(recipient),
              };
            } catch {
              return { recipient, intents: null };
            }
          }),
        );
        if (current) setGroups(loaded);
      } catch {
        if (current) setFailed(true);
      }
    }
    void load();
    return () => {
      current = false;
    };
  }, [reload]);

  const term = query.trim().toLowerCase();
  const capabilities = connected ? snapshot : null;
  const keyFor = (id: string, recipient?: string) =>
    JSON.stringify([recipient ?? "", id]);
  const channels = recipientsOnTunedRadios(connected ? comms : null);
  const catalog = (groups ?? []).flatMap((group) =>
    (group.intents ?? []).map((intent) => ({
      intent: {
        id: intent.id,
        description: intent.description,
        phrases: intent.phrases,
        followUp: [
          ...new Set(
            intent.parameter_grammar?.filter(
              (value) => value.trim() && value !== "[unk]",
            ),
          ),
        ],
      },
      recipient: group.recipient as string,
      channels: channels.get(intent.routing_category ?? ""),
    })),
  );
  const mapped = new Set(
    catalog.map((row) => keyFor(row.intent.id, row.recipient)),
  );
  for (const capability of capabilities ?? []) {
    if (!mapped.has(keyFor(capability.id, capability.recipient_class))) {
      catalog.push({
        intent: {
          id: capability.id,
          description: "",
          phrases: [],
          followUp: [],
        },
        recipient: capability.recipient_class ?? "",
        channels: channels.get(capability.routing_category ?? ""),
      });
    }
  }
  type SearchResult = (typeof catalog)[number] & {
    channel?: ChannelMatch;
    phrase?: string;
  };
  const results = catalog.flatMap<SearchResult>((row) => {
    if (
      (recipient && row.recipient !== recipient) ||
      (tunedOnly && !row.channels?.size)
    )
      return [];
    const matches = (
      body: string,
      contact?: { name: string; count: number },
    ) => {
      if (body.toLowerCase().includes(term)) return true;
      const form = addressForm(
        row.recipient,
        body,
        contact,
        connected ? comms?.player.callsign : null,
      );
      return [
        spokenPrefix(form.prefix),
        form.prefix,
        form.alternate?.replace("<Your callsign>", "Enfield One One"),
      ].some(
        (prefix) =>
          prefix &&
          `${prefix} ${body}`
            .toLowerCase()
            .replace(/[[\],]/g, "")
            .includes(term.replace(/[[\],]/g, "")),
      );
    };
    const metadataMatch = [
      row.intent.id,
      row.intent.description,
      row.recipient,
      ...row.intent.followUp,
    ].some((value) => value.toLowerCase().includes(term));
    if (tunedOnly && row.channels) {
      return [...row.channels.values()].flatMap((channel) => {
        const contact = { name: channel.contact, count: channel.count };
        const phrase = row.intent.phrases.find((body) =>
          matches(body, contact),
        );
        const groupMatch = [channel.radio, channel.contact].some((value) =>
          value.toLowerCase().includes(term),
        );
        return phrase || metadataMatch || groupMatch
          ? [{ ...row, channel, phrase: phrase ?? row.intent.phrases[0] }]
          : [];
      });
    }
    const phrase = row.intent.phrases.find((body) => matches(body));
    return phrase || metadataMatch
      ? [
          {
            ...row,
            channel: undefined,
            phrase: phrase ?? row.intent.phrases[0],
          },
        ]
      : [];
  });
  const commandCount = new Set(
    results.map((row) => keyFor(row.intent.id, row.recipient)),
  ).size;
  type ContactGroup = { label: string; count: number; rows: typeof results };
  const radioGroups = new Map<
    string,
    { label: string; contacts: Map<string, ContactGroup> }
  >();
  for (const row of results) {
    const match = row.channel;
    if (!match) continue;
    const radio = radioGroups.get(match.radioKey) ?? {
      label: match.radio,
      contacts: new Map<string, ContactGroup>(),
    };
    const contact = radio.contacts.get(match.contactKey) ?? {
      label: match.contact,
      count: match.count,
      rows: [],
    };
    contact.rows.push(row);
    radio.contacts.set(match.contactKey, contact);
    radioGroups.set(match.radioKey, radio);
  }
  function renderCommands(rows: typeof results, contact?: ContactGroup) {
    return (
      <ul className="phrasebook-list">
        {rows.map(({ intent, recipient, phrase, channels, channel }) => {
          const commandKey = JSON.stringify([
            channel?.radioKey,
            channel?.contactKey,
            recipient,
            intent.id,
          ]);
          const formFor = (body: string) =>
            addressForm(
              recipient,
              body,
              contact && { name: contact.label, count: contact.count },
              connected ? comms?.player.callsign : null,
            );
          const form = phrase && formFor(phrase);
          const optionalRecipient =
            form && form.prefix.startsWith("[")
              ? form.prefix.slice(1, -1)
              : undefined;
          const exampleSender =
            form &&
            (form.prefix.includes("<Your callsign>") ||
              form.alternate?.includes("<Your callsign>"));
          const missingAddress =
            form && (form.missingSender || form.missingRecipient);
          const otherPhrases = [...new Set(intent.phrases)].filter(
            (p) => p !== phrase,
          );
          return (
            <li key={`${recipient}:${intent.id}`}>
              <details
                key={term ? "search" : "browse"}
                open={term ? undefined : browseOpen.has(commandKey)}
              >
                {/* biome-ignore lint/a11y/noStaticElementInteractions: Native summary handles keyboard and pointer activation. */}
                <summary
                  onClick={(event) => {
                    if (!term) {
                      event.preventDefault();
                      toggleBrowse(commandKey);
                    }
                  }}
                >
                  {form && spokenPrefix(form.prefix) && (
                    <span className="phrasebook-prefix">
                      {spokenPrefix(form.prefix)}{" "}
                    </span>
                  )}
                  <span>
                    {missingAddress
                      ? `${intent.description || intent.id} (callsign required)`
                      : (phrase ?? (intent.description || intent.id))}
                  </span>
                </summary>
                <div className="phrasebook-detail">
                  {!tunedOnly && channels && (
                    <p>
                      {[...channels.values()]
                        .map((match) => `${match.contact} · ${match.radio}`)
                        .join(" / ")}
                    </p>
                  )}
                  <p>Recipient class: {recipient}</p>
                  {intent.description && <p>{intent.description}</p>}
                  {form && form.missingSender && (
                    <p>
                      The radio grammar needs your callsign before it can
                      recognize this ATC command.
                    </p>
                  )}
                  {form && form.missingRecipient && (
                    <p>A recipient callsign is required on this channel.</p>
                  )}
                  {!missingAddress && otherPhrases.length > 0 && (
                    <div>
                      <strong>Other wording</strong>
                      <ul>
                        {otherPhrases.map((p) => (
                          <li key={p}>
                            {spokenPrefix(formFor(p).prefix)} {p}
                          </li>
                        ))}
                      </ul>
                    </div>
                  )}
                  {!intent.phrases.length && <p>No spoken phrase listed.</p>}
                  {optionalRecipient && (
                    <p>
                      <strong>Optional recipient</strong>
                      <br />
                      {optionalRecipient}, {phrase}
                    </p>
                  )}
                  {intent.id === "COMMS.FLIGHT_RADIO_CHECK" && (
                    <p>
                      For Enfield One One, “Flight, radio check” and “Enfield,
                      radio check” address the whole flight. “Enfield One Two,
                      radio check” addresses one aircraft.
                    </p>
                  )}
                  {exampleSender && (
                    <p>Enfield One One is an example. Use your own callsign.</p>
                  )}
                  {form && form.alternate && (
                    <p>
                      <strong>Alternate address</strong>
                      <br />
                      {spokenPrefix(form.alternate)} {phrase}
                    </p>
                  )}
                  {intent.followUp.length > 0 && (
                    <div className="phrasebook-followup">
                      <strong>Follow-up words</strong>
                      <p>
                        After the initial phrase, say one of these separately.
                      </p>
                      <ul>
                        {intent.followUp.map((value) => (
                          <li key={value}>{value}</li>
                        ))}
                      </ul>
                    </div>
                  )}
                  <code>{intent.id}</code>
                </div>
              </details>
            </li>
          );
        })}
      </ul>
    );
  }
  const missing = groups
    ?.filter((group) => !group.intents)
    .map((group) => group.recipient);
  const hasRadioData =
    connected &&
    comms?.radios.some((radio) => radio.intercom || radio.frequency_mhz > 0);
  const hasTunedCommands = (selected: string) =>
    catalog.some(
      (row) =>
        (!selected || row.recipient === selected) && !!row.channels?.size,
    );
  const noClasses = groups?.length === 0;
  const empty =
    groups && !noClasses && !results.length && !failed && !missing?.length;
  const missingRadio = empty && tunedOnly && !hasRadioData;
  const missingRecipient =
    empty && tunedOnly && hasRadioData && !hasTunedCommands(recipient);
  const missingPhrase = empty && !missingRadio && !missingRecipient && !!term;
  const canWidenRecipient =
    missingRecipient && !!recipient && hasTunedCommands("");
  return (
    <section className="phrasebook">
      <h2>What can I say?</h2>
      <div className="phrasebook-filters">
        <label>
          Search phrases
          <input
            type="search"
            placeholder="Try “request landing”"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        </label>
        <label>
          Recipient
          <select
            value={recipient}
            onChange={(e) => setRecipient(e.target.value)}
          >
            <option value="">All recipients</option>
            {groups?.map((group) => (
              <option key={group.recipient}>{group.recipient}</option>
            ))}
          </select>
        </label>
      </div>
      {query && !missingPhrase && (
        <button type="button" onClick={() => setQuery("")}>
          Clear search
        </button>
      )}
      <label className="phrasebook-available">
        <input
          type="checkbox"
          checked={tunedOnly}
          onChange={(event) => setTunedOnly(event.target.checked)}
        />{" "}
        On tuned radios
      </label>
      {(noClasses || failed || !!missing?.length) && (
        <p role="alert">
          {noClasses
            ? "The local phrase catalog contains no recipient classes."
            : failed
              ? "Could not load the local catalog."
              : `Could not load phrases for ${missing?.join(", ")}.`}{" "}
          <button type="button" onClick={() => setReload((v) => v + 1)}>
            Retry
          </button>
        </p>
      )}
      <p role="status" className="phrasebook-count">
        {groups === null
          ? failed
            ? ""
            : "Loading local catalog…"
          : `${commandCount} matching command${commandCount === 1 ? "" : "s"}`}
      </p>
      {empty && (
        <div className="phrasebook-empty">
          {missingRadio ? (
            <>
              <p>
                Radio or recipient data unavailable. The current radio setup is
                needed to find tuned recipients.
              </p>
              <button type="button" onClick={() => setTunedOnly(false)}>
                Browse offline catalog
              </button>
            </>
          ) : missingRecipient ? (
            <>
              <p>
                {recipient
                  ? `No matching recipient for ${recipient} on the tuned radios.`
                  : "No matching recipients on the tuned radios."}
              </p>
              {canWidenRecipient ? (
                <button type="button" onClick={() => setRecipient("")}>
                  Show all tuned recipients
                </button>
              ) : (
                <button type="button" onClick={() => setTunedOnly(false)}>
                  Browse offline catalog
                </button>
              )}
            </>
          ) : missingPhrase ? (
            <>
              <p>No matching phrase for “{query.trim()}” in this selection.</p>
              <button type="button" onClick={() => setQuery("")}>
                Clear search
              </button>
            </>
          ) : (
            <p>No catalog entries in this selection.</p>
          )}
        </div>
      )}
      {tunedOnly
        ? [...radioGroups.entries()].map(([key, radio]) => (
            <section className="phrasebook-radio" key={key}>
              <h3>{radio.label}</h3>
              {[...radio.contacts.entries()].map(([contactKey, contact]) => (
                <details
                  key={JSON.stringify([contactKey, !!term])}
                  className="phrasebook-contact"
                  open={
                    !!term || browseOpen.has(JSON.stringify([key, contactKey]))
                  }
                >
                  {/* biome-ignore lint/a11y/noStaticElementInteractions: Native summary handles keyboard and pointer activation. */}
                  <summary
                    onClick={(event) => {
                      if (!term) {
                        event.preventDefault();
                        toggleBrowse(JSON.stringify([key, contactKey]));
                      }
                    }}
                  >
                    {contact.label}{" "}
                    <small>
                      {contact.rows.length}{" "}
                      {contact.rows.length === 1 ? "command" : "commands"}
                    </small>
                  </summary>
                  {renderCommands(contact.rows, contact)}
                </details>
              ))}
            </section>
          ))
        : renderCommands(results)}
    </section>
  );
}
