import { useEffect, useState } from "react";
import type { RioHost } from "../core/deploymentApi";

export function RioHostDiscovery({
  disabled,
  onSelect,
  browse,
  apple,
}: {
  disabled: boolean;
  apple: boolean;
  browse: () => Promise<RioHost[]>;
  onSelect: (address: string) => void;
}) {
  const [hosts, setHosts] = useState<RioHost[]>([]);
  const [message, setMessage] = useState("");
  const [searching, setSearching] = useState(false);
  const [scan, setScan] = useState(0);

  useEffect(() => {
    if (!scan || disabled) return;
    let active = true;
    let timer: number | undefined;

    async function refresh() {
      setSearching(true);
      try {
        const result = await browse();
        if (!active) return;
        setHosts(result);
        if (result.length) {
          setMessage("Choose a Rio Host or enter its address manually.");
        } else {
          const guidance = apple
            ? " Check Kiki’s access in Local Network settings."
            : "";
          setMessage(
            `No Rio Hosts found. Enter the address manually.${guidance}`,
          );
        }
        // Follow withdrawals and interface changes while the chooser is open.
        timer = window.setTimeout(() => void refresh(), 1000);
      } catch (error) {
        if (active) {
          setHosts([]);
          setMessage(String(error));
        }
      } finally {
        if (active) setSearching(false);
      }
    }

    function closeWhenHidden() {
      if (!document.hidden) return;
      setScan(0);
      setHosts([]);
      setSearching(false);
      setMessage("");
    }

    setHosts([]);
    setMessage("Searching the local network…");
    document.addEventListener("visibilitychange", closeWhenHidden);
    void refresh();
    return () => {
      active = false;
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", closeWhenHidden);
    };
  }, [scan, disabled, browse, apple]);

  return (
    <div className="rio-host-discovery">
      <button
        disabled={disabled || searching}
        onClick={() => setScan((previous) => previous + 1)}
        type="button"
      >
        Find Rio Hosts
      </button>
      {!disabled && message && <p role="status">{message}</p>}
      {!disabled && hosts.length > 0 && (
        <ul aria-label="Discovered Rio Hosts">
          {hosts.map(({ name, address }) => (
            <li key={JSON.stringify([name, address])}>
              <button
                disabled={disabled}
                onClick={() => {
                  onSelect(address);
                  setScan(0);
                  setSearching(false);
                  setHosts([]);
                  setMessage("");
                }}
                type="button"
              >
                {name} · {address}
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
