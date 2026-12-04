import { invoke } from "@tauri-apps/api/core";
import { byId, el } from "./dom";
import { logPanelOpen, refreshLog, reportToLog } from "./log";

interface InterfaceReport {
  interface: number;
  usage_page: number;
  usage: number;
  is_control: boolean;
  openable: boolean | null;
  error: string | null;
}

type Status = "ready" | "busy" | "no_control" | "missing" | "unchecked" | "error";

interface DeviceReport {
  id: string;
  name: string;
  bus: string;
  reference: string;
  status: Status;
  summary: string;
  interfaces: InterfaceReport[];
  conflicts: string[];
  hints: string[];
}

interface ScanReport {
  devices: DeviceReport[];
  hid_total: number;
}

const STATUS_LABEL: Record<Status, string> = {
  ready: "Pronto",
  busy: "Occupato",
  no_control: "Interfaccia diversa",
  missing: "Non trovato",
  unchecked: "Non verificato",
  error: "Errore",
};

function hex(n: number, digits: number): string {
  return "0x" + n.toString(16).toUpperCase().padStart(digits, "0");
}

function renderDevice(d: DeviceReport): HTMLElement {
  const card = el("article", "card");

  const head = el("div", "card-head");
  head.append(el("h2", undefined, d.name), el("span", "tag", d.bus), el("span", `pill ${d.status}`, STATUS_LABEL[d.status]));
  card.append(head, el("p", "summary", d.summary));

  if (d.hints.length > 0) {
    const list = el("ul", "hints");
    for (const h of d.hints) list.append(el("li", undefined, h));
    card.append(list);
  }

  const details = el("details");
  details.append(el("summary", undefined, "Dettagli tecnici"));
  const info = el("div", "mono");
  info.append(el("div", undefined, `Riferimento OpenRGB: ${d.reference}`));
  const control = d.interfaces.filter((i) => i.is_control);
  const others = d.interfaces.length - control.length;
  for (const i of control) {
    const state = i.openable ? "apribile" : `NON apribile (${i.error ?? "errore sconosciuto"})`;
    info.append(el("div", undefined, `Controllo: if${i.interface} page ${hex(i.usage_page, 4)} usage ${hex(i.usage, 2)} — ${state}`));
  }
  if (others > 0) info.append(el("div", undefined, `Altre interfacce HID (tastiera, mouse, ecc.): ${others}`));
  details.append(info);
  card.append(details);

  return card;
}

export async function scan(): Promise<void> {
  const button = byId<HTMLButtonElement>("rescan");
  const root = byId("devices");
  const footer = byId("footer");

  button.disabled = true;
  button.textContent = "Scansione…";
  try {
    const report = await invoke<ScanReport>("scan_devices");
    root.replaceChildren(...report.devices.map(renderDevice));
    footer.textContent = `Interfacce HID viste da Windows: ${report.hid_total}. La scansione è in sola lettura: non viene inviato nessun comando ai dispositivi.`;
  } catch (e) {
    reportToLog("error", `scan_devices fallito: ${String(e)}`);
    root.replaceChildren(el("p", "card", `Scansione fallita: ${String(e)}. Dettagli nel log.`));
  } finally {
    button.disabled = false;
    button.textContent = "Riscansiona";
    if (logPanelOpen()) void refreshLog();
  }
}

export function initDiagnostics(): void {
  byId("rescan").addEventListener("click", () => void scan());
}
