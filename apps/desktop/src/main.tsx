import { render } from "solid-js/web";
// Bundled fonts: the app works offline.
import "@fontsource-variable/mona-sans";
import "@fontsource-variable/geist-mono";
import "hack-font/build/web/hack.css";
// The design system is the single source: design/ at the repo root.
import "../../../design/tokens.css";
import "../../../design/base.css";
import "../../../design/components.css";
import "./app.css";
import App from "./App";
import { isMac } from "./platform";

document.documentElement.dataset.platform = isMac ? "mac" : "pc";

// The window takes file drops itself (dragDropEnabled is off), so a file let go
// outside a drop zone must not open in the webview in place of the app.
for (const type of ["dragover", "drop"] as const) {
  window.addEventListener(type, (e) => {
    if (e.defaultPrevented || !e.dataTransfer?.types.includes("Files")) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "none";
  });
}

render(() => <App />, document.getElementById("root")!);
