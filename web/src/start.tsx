import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { applyTheme, connect } from "./lib/store";

/** Plinth itself, for a window or a phone that is paired or about to be. */
export function start() {
  applyTheme();
  connect();
  createRoot(document.getElementById("root")!).render(<StrictMode><App /></StrictMode>);
}
