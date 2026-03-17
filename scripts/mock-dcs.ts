import { listen } from "bun";

const PORT = 44100;
const HOST = "127.0.0.1";

// Store telemetry intervals per socket
const telemetryIntervals = new Map<object, NodeJS.Timeout>();
// Track model time per socket
const modelTimePerSocket = new Map<object, number>();

console.log(`[MockDCS] Starting server on ${HOST}:${PORT}...`);

const server = listen({
  hostname: HOST,
  port: PORT,
  socket: {
    open(socket) {
      console.log("[MockDCS] Client connected!");

      // Send handshake
      const handshake = {
        type: "hello",
        version: "1.2.0",
        source: "dcs",
      };
      socket.write(`${JSON.stringify(handshake)}\n`);
      console.log(`[MockDCS] Sent handshake: ${JSON.stringify(handshake)}`);

      // Initialize model time for this socket
      modelTimePerSocket.set(socket, 1234.5);

      // Start telemetry timer (every 100ms)
      const telemetryInterval = setInterval(() => {
        const modelTime = modelTimePerSocket.get(socket) || 1234.5;
        const telemetry = {
          type: "telemetry",
          payload: {
            indicated_airspeed_kt: 293.0,
            vertical_speed_fpm: -500.0,
            mach_number: 0.82,
            model_time_s: modelTime,
          },
        };
        socket.write(`${JSON.stringify(telemetry)}\n`);
        // Increment model time by 0.1 for next send
        modelTimePerSocket.set(socket, modelTime + 0.1);
      }, 100);

      // Store interval for cleanup on close
      telemetryIntervals.set(socket, telemetryInterval);
    },

    data(socket, data) {
      const text = new TextDecoder().decode(data);
      const lines = text.split("\n");

      for (const line of lines) {
        const trimmed = line.trim();
        if (!trimmed) continue;

        try {
          const msg = JSON.parse(trimmed);

          // Log for verification
          console.log(`[MockDCS] Received: ${JSON.stringify(msg)}`);

          if (msg.type === "comm_send") {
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

      // Clear telemetry interval
      const interval = telemetryIntervals.get(socket);
      if (interval) {
        clearInterval(interval);
        telemetryIntervals.delete(socket);
      }

      // Clean up model time tracking
      modelTimePerSocket.delete(socket);
    },

    error(_socket, error) {
      console.error("[MockDCS] Socket error:", error);
    },
  },
});

console.log(`[MockDCS] Listening on ${HOST}:${server.port}...`);
