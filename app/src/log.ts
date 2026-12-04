import { invoke } from "@tauri-apps/api/core";
import { byId } from "./dom";

interface LogView {
  dir: string;
  file: string | null;
  tail: string;
}

// Ogni errore del frontend va nel log centralizzato, accanto a quelli del backend.
export function reportToLog(level: "error" | "warn" | "info", message: string): void {
  invoke("log_frontend", { level, message }).catch(() => {
    // Se anche il log fallisce non c'è altro posto dove scriverlo.
    console.error("log_frontend fallito:", message);
  });
}

export function installGlobalErrorHandlers(): void {
  window.addEventListener("error", (e) => {
    reportToLog("error", `${e.message} (${e.filename}:${e.lineno}:${e.colno})`);
  });
  window.addEventListener("unhandledrejection", (e) => {
    const reason = e.reason instanceof Error ? (e.reason.stack ?? e.reason.message) : String(e.reason);
    reportToLog("error", `Promise rifiutata senza gestione: ${reason}`);
  });
}

/** La pagina del log è quella visibile in questo momento? */
export function logPanelOpen(): boolean {
  return !byId("view-log").hidden;
}

export async function refreshLog(): Promise<void> {
  const view = byId("log-view");
  const fileLabel = byId("log-file");
  try {
    const log = await invoke<LogView>("read_log", { lines: 300 });
    fileLabel.textContent = log.file ? `${log.dir}\\${log.file}` : log.dir;
    view.textContent = log.tail || "(log vuoto)";
    view.scrollTop = view.scrollHeight;
  } catch (e) {
    view.textContent = `Impossibile leggere il log: ${String(e)}`;
  }
}

export function setupLogPanel(): void {
  byId("log-refresh").addEventListener("click", () => void refreshLog());
  byId("log-open").addEventListener("click", () => {
    invoke("open_log_dir").catch((e) => reportToLog("error", `open_log_dir: ${String(e)}`));
  });
}
