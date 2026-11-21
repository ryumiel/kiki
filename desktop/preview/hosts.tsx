import ReactDOM from "react-dom/client";
import { installSettingsHostScenario } from "./hostsTransport";

installSettingsHostScenario();
// Native observation evaluates at import time. Install the explicit substitute first.
const { default: App } = await import("../src/App");
const root = document.getElementById("root");
if (!root) throw new Error("Missing actual-host root");
ReactDOM.createRoot(root).render(<App />);
