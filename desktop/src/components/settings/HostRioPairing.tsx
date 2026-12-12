import { QRCodeSVG } from "qrcode.react";
import { useEffect, useRef, useState } from "react";
import { discoverRioHosts } from "../../core/deploymentApi";
import { invokeCommand } from "../../core/invoke";
import { RioHostDiscovery } from "../RioHostDiscovery";

const apple = /Macintosh/.test(navigator.userAgent);
const hasDesktopRioDiscovery = apple || /Windows/.test(navigator.userAgent);

type Invitation = { address: string; code: string };
type Installation = { id: string; device: string; app: string };
type Pairings = { instance: string; installations: Installation[] };

export function HostRioPairing({
  active,
  connect,
}: {
  active: boolean;
  connect?: (endpoint: string) => Promise<void>;
}) {
  const [address, setAddress] = useState("");
  const [code, setCode] = useState("");
  const [entries, setEntries] = useState<Pairings | null>(null);
  const [invitation, setInvitation] = useState<Invitation | null>(null);
  const [selected, setSelected] = useState<Installation | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  const sequence = useRef(0);

  useEffect(() => {
    if (active) return;
    sequence.current += 1;
    setAddress("");
    setCode("");
    setEntries(null);
    setInvitation(null);
    setSelected(null);
    setBusy(false);
    setMessage("");
  }, [active]);

  useEffect(() => {
    if (!invitation) return;
    const timer = window.setTimeout(() => setInvitation(null), 5 * 60 * 1000);
    return () => window.clearTimeout(timer);
  }, [invitation]);

  async function run(action: (current: () => boolean) => Promise<void>) {
    const id = ++sequence.current;
    const current = () => sequence.current === id;
    setBusy(true);
    setMessage("");
    try {
      await action(current);
    } catch (error) {
      if (current()) setMessage(String(error));
    } finally {
      if (current()) setBusy(false);
    }
  }

  if (!active) return null;
  return (
    <section aria-label="Local Rio pairing">
      <h2>Local Rio pairing</h2>
      <p>
        Every paired installation can submit feedback and read all past and
        future reports on this Rio. Review existing pairings before upgrading.
      </p>
      <button
        type="button"
        disabled={busy}
        onClick={() => {
          setInvitation(null);
          void run(async (current) => {
            const value = await invokeCommand<Invitation>("host_rio_pair_code");
            if (current()) setInvitation(value);
          });
        }}
      >
        Add client
      </button>{" "}
      <button
        type="button"
        disabled={busy}
        onClick={() => {
          setEntries(null);
          setSelected(null);
          void run(async (current) => {
            const value = await invokeCommand<Pairings>("host_rio_pair_list");
            if (current()) setEntries(value);
          });
        }}
      >
        List paired installations
      </button>
      {invitation && (
        <div>
          <dl>
            <dt>Rio address</dt>
            <dd>
              <code>{invitation.address}</code>
            </dd>
            <dt>One-time code</dt>
            <dd>
              <code>{invitation.code}</code>
            </dd>
          </dl>
          <QRCodeSVG
            value={invitation.code}
            size={174}
            level="M"
            marginSize={4}
            title="Rio invitation QR code"
          />
          <button type="button" onClick={() => setInvitation(null)}>
            Hide code
          </button>
        </div>
      )}
      {entries &&
        (entries.installations.length ? (
          <ul>
            {entries.installations.map((entry) => (
              <li key={entry.id}>
                {entry.device} · {entry.app} <code>{entry.id}</code>{" "}
                <button
                  type="button"
                  disabled={busy || selected !== null}
                  onClick={() => setSelected(entry)}
                >
                  Revoke
                </button>
              </li>
            ))}
          </ul>
        ) : (
          <p>No paired installations.</p>
        ))}
      {entries && selected && (
        <fieldset>
          <legend>Confirm revocation</legend>
          <p>
            Revoke {selected.device} · {selected.app} ({selected.id})?
          </p>
          <button
            type="button"
            disabled={busy}
            onClick={() => {
              setSelected(null);
              setEntries(null);
              void run(async (current) => {
                await invokeCommand<void>("host_rio_pair_revoke", {
                  instance: entries.instance,
                  id: selected.id,
                });
                if (current()) setMessage("Installation revoked.");
              });
            }}
          >
            Confirm revoke
          </button>{" "}
          <button type="button" onClick={() => setSelected(null)}>
            Cancel
          </button>
        </fieldset>
      )}
      <h3>Pair this installation</h3>
      <p>Pairing grants access to all feedback reports on the selected Rio.</p>
      {hasDesktopRioDiscovery && (
        <RioHostDiscovery
          apple={apple}
          browse={discoverRioHosts}
          disabled={busy}
          onSelect={setAddress}
        />
      )}
      <label>
        Rio host address
        <input
          value={address}
          onChange={(event) => setAddress(event.currentTarget.value)}
          placeholder="192.168.1.20:7202"
          maxLength={128}
          autoComplete="off"
        />
      </label>
      <label>
        One-time code
        <input
          type="password"
          value={code}
          onChange={(event) => setCode(event.currentTarget.value)}
          maxLength={128}
          autoComplete="off"
        />
      </label>
      <button
        type="button"
        disabled={busy || !address.trim() || !code.trim()}
        onClick={() => {
          const oneTime = code.trim();
          setCode("");
          void run(async (current) => {
            const endpoint = await invokeCommand<string>(
              "desktop_pair_protected_rio",
              {
                address: address.trim(),
                code: oneTime,
              },
            );
            if (!current()) return;
            if (connect) await connect(endpoint);
            if (current()) setMessage("Pairing saved.");
          });
        }}
      >
        Pair with Rio
      </button>{" "}
      <button
        type="button"
        disabled={busy}
        onClick={() => {
          void run(async (current) => {
            const endpoint = await invokeCommand<string>(
              "desktop_reconnect_protected_rio",
              {
                address: address.trim() || null,
              },
            );
            if (!current()) return;
            if (connect) await connect(endpoint);
            if (current()) setMessage("Pairing verified.");
          });
        }}
      >
        {connect ? "Connect with saved pairing" : "Verify saved pairing"}
      </button>
      {message && <p role="status">{message}</p>}
    </section>
  );
}
