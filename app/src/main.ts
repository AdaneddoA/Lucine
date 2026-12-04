import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { DevicePage } from "./device-page";
import { initDiagnostics, scan } from "./diagnostics";
import { byId, el } from "./dom";
import { FansPage } from "./fans-page";
import { LcdPage } from "./lcd-page";
import { PresetsPage } from "./presets-page";
import { StartupPage } from "./startup-page";
import type { IconName } from "./icons";
import { installGlobalErrorHandlers, refreshLog, reportToLog, setupLogPanel } from "./log";
import { initSettings } from "./settings";
import { type NavItem, Sidebar } from "./sidebar";
import type { DeviceState, EngineState, Frame } from "./types";

installGlobalErrorHandlers();

const DEVICE_ICONS: Record<string, IconName> = {
  "msi-board": "board",
  ram: "ram",
  keyboard: "keyboard",
  mouse: "mouse",
};

const STORAGE_KEY = "lucine.lastView";

function savedView(): string | null {
  try {
    return localStorage.getItem(STORAGE_KEY);
  } catch {
    return null; // storage bloccato: non è un errore, si parte dalla prima pagina
  }
}

function rememberView(id: string): void {
  try {
    localStorage.setItem(STORAGE_KEY, id);
  } catch {
    // vedi sopra
  }
}

async function main(): Promise<void> {
  setupLogPanel();
  initDiagnostics();

  const content = byId("content");
  const pages = new Map<string, HTMLElement>();
  const devicePages = new Map<string, DevicePage>();
  let sidebar: Sidebar;
  let diagLoaded = false;
  const fansPage = new FansPage();
  const lcdPage = new LcdPage();
  let presetsPage: PresetsPage | null = null;
  const startupPage = new StartupPage();

  const show = (id: string): void => {
    if (!pages.has(id)) return;
    for (const [key, page] of pages) page.hidden = key !== id;
    sidebar.setActive(id);
    rememberView(id);
    fansPage.setVisible(id === "fans");
    lcdPage.setVisible(id === "lcd");
    presetsPage?.setVisible(id === "presets");
    startupPage.setVisible(id === "startup");
    devicePages.get(id)?.redraw();
    if (id === "diag" && !diagLoaded) {
      diagLoaded = true;
      void scan();
    }
    if (id === "log") void refreshLog();
  };

  // Pagine fisse: diagnostica e log (già nell'HTML).
  pages.set("diag", byId("view-diag"));
  pages.set("log", byId("view-log"));
  pages.set("settings", byId("view-settings"));
  initSettings().catch((e) => reportToLog("error", `impostazioni: ${String(e)}`));

  let engine: EngineState | null = null;
  try {
    engine = await invoke<EngineState>("engine_state");
  } catch (e) {
    reportToLog("error", `engine_state fallito: ${String(e)}`);
    const card = el("div", "card");
    card.append(el("h2", undefined, "Motore effetti non disponibile"), el("p", "muted", `${String(e)}. Dettagli nel log.`));
    const fallback = el("section", "page");
    fallback.append(card);
    fallback.hidden = true;
    content.append(fallback);
    pages.set("engine-error", fallback);
  }

  const top: NavItem[] = [];
  const makeDevicePage = (device: DeviceState, effects: EngineState["effects"]): DevicePage => {
    const iconName = DEVICE_ICONS[device.id] ?? "board";
    return new DevicePage(device, effects, iconName, (live) => sidebar.setBadge(device.id, live ? "live" : device.ready ? "none" : "soon"));
  };

  if (engine) {
    presetsPage = new PresetsPage(engine, (next) => {
      // Dopo "Usa": ogni pagina viene rifatta con i valori nuovi (i controlli non si aggiornano da soli).
      for (const device of next.devices) {
        const old = devicePages.get(device.id);
        if (!old) continue;
        const page = makeDevicePage(device, next.effects);
        page.root.hidden = old.root.hidden;
        old.dispose();
        old.root.replaceWith(page.root);
        devicePages.set(device.id, page);
        pages.set(device.id, page.root);
      }
    });
    pages.set("presets", presetsPage.root);
    content.append(presetsPage.root);
    top.push({ id: "presets", label: "Preset", icon: "preset", badge: "none" });

    for (const device of engine.devices) {
      const page = makeDevicePage(device, engine.effects);
      devicePages.set(device.id, page);
      pages.set(device.id, page.root);
      content.append(page.root);
      top.push({ id: device.id, label: device.name, icon: DEVICE_ICONS[device.id] ?? "board", badge: device.ready ? "none" : "soon" });
    }
  } else {
    top.push({ id: "engine-error", label: "Componenti", icon: "board", badge: "none" });
  }

  pages.set("lcd", lcdPage.root);
  content.append(lcdPage.root);
  top.push({ id: "lcd", label: "Schermo", icon: "screen", badge: "none" });

  pages.set("fans", fansPage.root);
  content.append(fansPage.root);
  top.push({ id: "fans", label: "Ventole", icon: "fan", badge: "none" });

  pages.set("startup", startupPage.root);
  content.append(startupPage.root);

  const bottom: NavItem[] = [
    { id: "startup", label: "Avvio", icon: "power", badge: "none" },
    { id: "settings", label: "Impostazioni", icon: "sliders", badge: "none" },
    { id: "diag", label: "Diagnostica", icon: "activity", badge: "none" },
    { id: "log", label: "Log", icon: "terminal", badge: "none" },
  ];
  sidebar = new Sidebar(byId("sidebar"), top, bottom, show);

  await listen<Frame>("engine-frame", (e) => devicePages.get(e.payload.device)?.onFrame(e.payload));

  const wanted = savedView();
  show(wanted && pages.has(wanted) ? wanted : (top[0]?.id ?? "diag"));
}

window.addEventListener("DOMContentLoaded", () => {
  main().catch((e) => reportToLog("error", `avvio dell'interfaccia fallito: ${String(e)}`));
});
