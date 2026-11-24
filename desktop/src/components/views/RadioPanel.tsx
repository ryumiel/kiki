import type { CommsChangedPayload } from "../../contracts/CommsChangedPayload";

export function RadioPanel({ comms }: { comms: CommsChangedPayload | null }) {
  const radios = comms?.radios ?? [];
  const recipients = comms?.recipients;
  const hasContacts = Object.values(recipients ?? {}).some(
    (contacts) => (contacts?.length ?? 0) > 0,
  );
  const hasMission = Object.values(comms?.mission ?? {}).some(
    (value) => value != null,
  );

  let rosterMessage: string | undefined;
  if (!hasMission && !hasContacts) {
    rosterMessage = "Comms or mission data unavailable";
  } else if (
    comms?.roster_observed === false ||
    (!comms?.roster_observed && !hasContacts)
  ) {
    rosterMessage = "Roster not yet observed";
  } else if (!hasContacts) {
    rosterMessage = "No contacts in the received roster";
  }

  const missionLabel = comms?.mission?.title ?? comms?.mission?.theatre ?? "—";
  const playerLabel = comms?.player?.callsign ?? comms?.player?.username ?? "—";

  return (
    <div className="tab-content radio-panel-tab">
      {/* Mission Info */}
      <div className="panel">
        <h2>Mission</h2>
        <div className="status-grid">
          <div className="status-item">
            <span className="label">Mission</span>
            <span className="value">{missionLabel}</span>
          </div>
          <div className="status-item">
            <span className="label">Player</span>
            <span className="value">{playerLabel}</span>
          </div>
          {comms?.mission?.theatre != null && (
            <div className="status-item">
              <span className="label">Theatre</span>
              <span className="value">{comms.mission.theatre}</span>
            </div>
          )}
          {comms?.mission?.multiplayer != null && (
            <div className="status-item">
              <span className="label">Multiplayer</span>
              <span className="value">
                {comms.mission.multiplayer ? "Yes" : "No"}
              </span>
            </div>
          )}
          {comms?.player?.coalition != null && (
            <div className="status-item">
              <span className="label">Coalition</span>
              <span className="value">{comms.player.coalition}</span>
            </div>
          )}
          {comms?.player?.airborne != null && (
            <div className="status-item">
              <span className="label">Airborne</span>
              <span className="value">
                {comms.player.airborne ? "Yes" : "No"}
              </span>
            </div>
          )}
        </div>
      </div>

      {/* Radio State Grid */}
      <div className="panel">
        <h2>Radios</h2>
        {radios.length === 0 ? (
          <p className="radio-panel-empty">No radio data available</p>
        ) : (
          <div className="radio-panel-grid">
            {radios.map((radio) => {
              const frequencyMhz = radio.frequency_mhz ?? null;
              return (
                <div
                  key={`${radio.name}-${frequencyMhz ?? "unknown"}-${radio.modulation ?? "none"}`}
                  className="radio-panel-card"
                >
                  <div className="radio-panel-card-header">
                    <span className="radio-panel-card-name">{radio.name}</span>
                    {radio.guard && (
                      <span className="radio-panel-guard-badge">GRD</span>
                    )}
                  </div>
                  <div className="radio-panel-card-freq">
                    {frequencyMhz != null
                      ? `${frequencyMhz.toFixed(3)} MHz`
                      : "Unknown"}
                  </div>
                  {radio.modulation && (
                    <div className="radio-panel-card-mod">
                      {radio.modulation}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>

      {/* Contact Roster */}
      <div className="panel">
        <h2>Contact Roster</h2>
        {rosterMessage ? (
          <p className="radio-panel-empty">{rosterMessage}</p>
        ) : (
          <div className="radio-panel-roster">
            {Object.entries(recipients ?? {}).map(([category, contacts]) => (
              <div key={category} className="radio-panel-roster-group">
                <h3 className="radio-panel-roster-category">{category}</h3>
                <div className="radio-panel-roster-list">
                  {contacts?.map((info) => (
                    <div
                      key={`${info.id_ ?? info.callsign}-${info.callsign}`}
                      className="radio-panel-roster-item"
                    >
                      <span className="radio-panel-roster-callsign">
                        {info.callsign}
                      </span>
                      {info.type && (
                        <span className="radio-panel-roster-cat">
                          {info.type}
                        </span>
                      )}
                      {info.freq != null && (
                        <span className="radio-panel-roster-freq">
                          {info.freq.toFixed(3)} MHz
                        </span>
                      )}
                    </div>
                  ))}
                </div>
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
