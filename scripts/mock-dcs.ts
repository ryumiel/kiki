import { listen } from "bun";

const PORT = 44100;
const HOST = "127.0.0.1";

interface Peer {
  decoder: TextDecoder;
  pending: string;
  timer?: ReturnType<typeof setInterval>;
}

console.log(`[MockDCS] Starting server on ${HOST}:${PORT}...`);

const server = listen<Peer>({
  hostname: HOST,
  port: PORT,
  socket: {
    open(socket) {
      console.log("[MockDCS] Client connected!");

      socket.data = { decoder: new TextDecoder(), pending: "" };
    },

    data(socket, data) {
      const peer = socket.data;
      peer.pending += peer.decoder.decode(data, { stream: true });
      const lines = peer.pending.split("\n");
      peer.pending = lines.pop() ?? "";

      for (const line of lines) {
        const trimmed = line.trim();
        if (!trimmed) continue;

        try {
          const msg = JSON.parse(trimmed);

          // Log for verification
          console.log(`[MockDCS] Received: ${JSON.stringify(msg)}`);

          if (!peer.timer) {
            if (
              msg.protocol !== 1 ||
              msg.role !== "core" ||
              typeof msg.challenge !== "string" ||
              !/^[0-9a-f]{32}$/.test(msg.challenge) ||
              msg.producer_id !== null ||
              msg.stream_id !== null
            ) {
              socket.end();
              return;
            }
            const epoch = `mock-${msg.challenge}`;
            const player_epoch = `${epoch}:pilot`;
            const registration = {
              producer_id: "kiki_export",
              registration_id: `${epoch}:registration`,
              stream_id: `${epoch}:export`,
              epoch,
              player_epoch,
            };
            const welcome = {
              protocol: 1,
              challenge: msg.challenge,
              registration_id: `${epoch}:core`,
              phase: "active",
              epoch,
              player_epoch,
              lifecycle_sequence: 1,
              owner_snapshot: {
                owner_control_sequence: 0,
                epoch,
                player_epoch,
                registrations: [registration],
              },
            };
            socket.write(`${JSON.stringify(welcome)}\n`);
            let sequence = 0;
            peer.timer = setInterval(() => {
              const elapsed_s = 1234.5 + sequence / 10;
              sequence++;
              const capture = {
                protocol: 1,
                ...registration,
                sequence,
                frame_id: `${registration.stream_id}:f:${sequence}`,
                kind: "state",
                game_time: { elapsed_s },
                payload: {
                  indicated_airspeed_kt: 293,
                  vertical_speed_fpm: -500,
                  mach_number: 0.82,
                  model_time_s: elapsed_s,
                },
              };
              socket.write(`${JSON.stringify(capture)}\n`);
            }, 100);
          } else if (msg.type === "comm_send") {
            const id = msg.id;
            console.log(`[MockDCS] Processing comm_send ID: ${id}`);

            // Simulate DCS processing delay
            setTimeout(() => {
              const response = {
                type: "response",
                id: id,
                success: true,
              };
              const responseStr = `${JSON.stringify(response)}\n`;
              socket.write(responseStr);
              console.log(
                `[MockDCS] Sent response: ${JSON.stringify(response)}`,
              );
            }, 100);
          } else if (msg.type === "device_action") {
            console.log(`[MockDCS] Device action: ${JSON.stringify(msg)}`);
          } else {
            console.log(`[MockDCS] Other command: ${JSON.stringify(msg)}`);
          }
        } catch (e) {
          console.error(`[MockDCS] Failed to parse JSON: ${trimmed}`, e);
        }
      }
    },

    close(socket) {
      console.log("[MockDCS] Client disconnected");

      clearInterval(socket.data.timer);
    },

    error(_socket, error) {
      console.error("[MockDCS] Socket error:", error);
    },
  },
});

console.log(`[MockDCS] Listening on ${HOST}:${server.port}...`);
