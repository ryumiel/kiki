import ReactDOM from "react-dom/client";
import { installSettingsHostScenario } from "./hostsTransport";

installSettingsHostScenario();
// Native observation evaluates at import time. Install the explicit substitute first.
const { default: App } = await import("../src/App");
const root = document.getElementById("root");
if (!root) throw new Error("Missing actual-host root");
const comparison =
  new URLSearchParams(location.search).get("layout") === "shortcuts";
ReactDOM.createRoot(root).render(
  comparison ? <App integrationSettingsLayout="shortcuts" /> : <App />,
);
