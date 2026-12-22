import { createRoot } from "react-dom/client";
import { App } from "./App";
import "./style.css";

createRoot(document.getElementById("root")!).render(<App />);

if (import.meta.env.VITE_IPC_SMOKE === "true") {
  import("./ipc-smoke").then(m => m.smoke()).catch(() => {
    document.documentElement.dataset.ipc = "failed";
  });
}
