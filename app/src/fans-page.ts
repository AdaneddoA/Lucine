import { invoke } from "@tauri-apps/api/core";
import { el } from "./dom";
import { icon } from "./icons";
import { reportToLog } from "./log";
import type { FanChannelMode, FanChannelState, FanProfile, FanSettings, FanState } from "./types";

const PROFILES: { id: FanProfile; label: string; description: string }[] = [
  { id: "auto", label: "Automatico", description: "Comanda la scheda madre (BIOS): Lucine non tocca nulla." },
  { id: "silent", label: "Silenzioso", description: "Ventole al minimo finché la CPU non scalda (sopra i 55 °C)." },
  { id: "balanced", label: "Bilanciato", description: "Un compromesso tra rumore e temperature." },
  { id: "performance", label: "Prestazioni", description: "CPU più fredda, ventole più rumorose." },
];

const MODE_LABELS: Record<FanChannelMode, string> = {
  profile: "Segue il profilo",
  auto: "Automatico (BIOS)",
  fixed: "Fisso",
};

const ROLE: Record<string, string> = { pump: "pompa / CPU", fan: "ventole" };

/** Colore del "calore": dal blu (fresco) al verde, al giallo, al rosso. */
function heatColor(celsius: number): string {
  const k = Math.min(1, Math.max(0, (celsius - 30) / 60));
  return `hsl(${Math.round(205 - k * 200)} 85% 58%)`;
}

function heatWord(celsius: number): string {
  if (celsius < 45) return "Fresca";
  if (celsius < 65) return "Normale";
  if (celsius < 80) return "Calda";
  return "Molto calda";
}

const SVG_NS = "http://www.w3.org/2000/svg";
const RING_RADIUS = 42;
const RING_LENGTH = 2 * Math.PI * RING_RADIUS;

interface TempTile {
  root: HTMLElement;
  value: HTMLElement;
  word: HTMLElement | null;
  fill: SVGCircleElement | HTMLElement;
  big: boolean;
}

interface RowRefs {
  reading: HTMLElement;
  status: HTMLElement;
  slider: HTMLInputElement;
  value: HTMLElement;
  sliderRow: HTMLElement;
  box: HTMLElement;
}

/** Pagina delle ventole: profilo, temperature e potenza di ogni connettore. */
export class FansPage {
  readonly root = el("section", "page");

  private settings: FanSettings | null = null;
  private profileButtons = new Map<FanProfile, HTMLButtonElement>();
  private profileText = el("p", "muted fx-desc");
  private tempsBig = el("div", "temp-big");
  private tempsSmall = el("div", "temp-small");
  private tiles = new Map<string, TempTile>();
  private emergency = el("p", "alert");
  private rowsBox = el("div", "fan-rows");
  private rows = new Map<number, RowRefs>();
  private errorEl = el("p", "alert");
  /** Messaggio dell'ultima azione: resta finché non se ne fa un'altra, non sparisce al prossimo aggiornamento. */
  private notice = "";
  private problem = "";
  private adminBtn = el("button", "btn", "Riavvia Lucine come amministratore");
  private installBtn = el("button", "btn", "Installa il componente per le ventole (incorporato in Lucine)");
  private timer: number | undefined;
  private saveTimer: number | undefined;

  constructor() {
    this.root.hidden = true;
    const head = el("header", "page-head");
    const badge = el("div", "page-icon");
    badge.append(icon("fan", 26));
    const titles = el("div", "page-titles");
    titles.append(el("h1", undefined, "Ventole"), el("p", "sub", "La velocità segue la temperatura della CPU."));
    head.append(badge, titles);

    const profileCard = el("div", "card");
    profileCard.append(el("h2", "card-title", "Profilo"));
    const grid = el("div", "fx-grid");
    for (const p of PROFILES) {
      const b = el("button", "fx", p.label);
      b.type = "button";
      b.addEventListener("click", () => this.chooseProfile(p.id));
      this.profileButtons.set(p.id, b);
      grid.append(b);
    }
    profileCard.append(grid, this.profileText);

    const readCard = el("div", "card");
    readCard.append(el("h2", "card-title", "Temperature"), this.tempsBig, this.tempsSmall, this.emergency);

    const channelsCard = el("div", "card");
    channelsCard.append(
      el("h2", "card-title", "Connettori"),
      el("p", "muted small", "«Identifica» porta un connettore al massimo per 6 secondi: ascolta quali ventole girano più forte."),
      this.rowsBox,
    );

    this.adminBtn.type = "button";
    this.adminBtn.hidden = true;
    this.adminBtn.addEventListener("click", () => {
      invoke("relaunch_as_admin").catch((e) => {
        reportToLog("error", `relaunch_as_admin fallito: ${String(e)}`);
        this.setNotice(`Riavvio non riuscito: ${String(e)}`);
      });
    });
    this.installBtn.type = "button";
    this.installBtn.hidden = true;
    this.installBtn.addEventListener("click", () => {
      this.installBtn.disabled = true;
      this.setNotice("Installazione in corso: conferma la richiesta di Windows…");
      invoke("install_pawnio")
        .then(() => this.setNotice("Componente installato: riavvio del controllo tra pochi secondi."))
        .catch((e) => {
          reportToLog("error", `install_pawnio fallito: ${String(e)}`);
          this.setNotice(`Installazione non riuscita: ${String(e)}`);
        })
        .finally(() => (this.installBtn.disabled = false));
    });
    this.errorEl.setAttribute("role", "alert");
    this.emergency.setAttribute("role", "alert");

    this.root.append(head, profileCard, readCard, channelsCard, this.errorEl, this.installBtn, this.adminBtn);
  }

  /** Mostra/nasconde la pagina: si aggiorna solo finché è visibile. */
  setVisible(visible: boolean): void {
    if (visible && this.timer === undefined) {
      void this.refresh();
      this.timer = window.setInterval(() => void this.refresh(), 1500);
    } else if (!visible && this.timer !== undefined) {
      window.clearInterval(this.timer);
      this.timer = undefined;
    }
  }

  private async refresh(): Promise<void> {
    try {
      this.apply(await invoke<FanState>("fans_state"));
    } catch (e) {
      reportToLog("error", `fans_state fallito: ${String(e)}`);
      this.problem = `Ventole non leggibili: ${String(e)}`;
      this.showError();
    }
  }

  private setNotice(text: string): void {
    this.notice = text;
    this.showError();
  }

  private showError(): void {
    this.errorEl.textContent = this.notice || this.problem;
  }

  private apply(state: FanState): void {
    if (!this.settings) this.settings = state.settings;
    this.problem = state.ready ? "" : (state.error ?? "Cerco il chip delle ventole…");
    if (state.ready && this.notice.startsWith("Componente installato")) this.notice = "";
    this.showError();
    this.adminBtn.hidden = !state.needs_admin;
    this.installBtn.hidden = !state.needs_driver;
    this.emergency.textContent = state.emergency ? "CPU sopra i 90 °C: ventole al massimo." : "";

    this.renderTemps(state);

    this.renderProfile();
    if (this.rows.size === 0 && state.channels.length > 0) this.buildRows(state.channels);
    for (const c of state.channels) this.updateRow(c);
  }

  private renderTemps(state: FanState): void {
    const readings = state.ready ? [{ name: "CPU", celsius: state.temp }, ...state.sensors.filter((s) => s.name !== "CPU")] : [];
    const seen = new Set<string>();
    for (const r of readings) {
      seen.add(r.name);
      let tile = this.tiles.get(r.name);
      if (!tile) {
        tile = this.buildTile(r.name, r.name === "CPU" || r.name === "GPU");
        this.tiles.set(r.name, tile);
        (tile.big ? this.tempsBig : this.tempsSmall).append(tile.root);
      }
      const color = heatColor(r.celsius);
      const fraction = Math.min(1, Math.max(0, r.celsius / 100));
      tile.root.style.setProperty("--heat", color);
      tile.value.textContent = r.celsius.toFixed(0);
      if (tile.word) tile.word.textContent = heatWord(r.celsius);
      if (tile.fill instanceof SVGElement) tile.fill.setAttribute("stroke-dashoffset", String(RING_LENGTH * (1 - fraction)));
      else tile.fill.style.width = `${Math.max(3, fraction * 100)}%`;
    }
    for (const [name, tile] of this.tiles) {
      if (!seen.has(name)) {
        tile.root.remove();
        this.tiles.delete(name);
      }
    }
    // CPU prima della GPU, qualunque sia l'ordine di arrivo.
    const gpu = this.tiles.get("GPU");
    const cpu = this.tiles.get("CPU");
    if (cpu && gpu && cpu.root.nextElementSibling !== gpu.root) this.tempsBig.prepend(cpu.root);
  }

  private buildTile(name: string, big: boolean): TempTile {
    const root = el("div", big ? "temp-tile big" : "temp-tile");
    const value = el("span", "temp-value mono");
    const unit = el("small", "temp-unit", "°C");
    if (!big) {
      const bar = el("div", "temp-bar");
      const fill = el("div", "temp-fill");
      bar.append(fill);
      const top = el("div", "temp-top");
      top.append(el("span", "temp-name", name));
      const num = el("span", "temp-num");
      num.append(value, unit);
      top.append(num);
      root.append(top, bar);
      return { root, value, word: null, fill, big };
    }
    const svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("viewBox", "0 0 100 100");
    svg.setAttribute("class", "temp-ring");
    svg.setAttribute("aria-hidden", "true");
    const track = document.createElementNS(SVG_NS, "circle");
    const fill = document.createElementNS(SVG_NS, "circle");
    for (const [c, cls] of [[track, "ring-track"], [fill, "ring-fill"]] as const) {
      c.setAttribute("cx", "50");
      c.setAttribute("cy", "50");
      c.setAttribute("r", String(RING_RADIUS));
      c.setAttribute("fill", "none");
      c.setAttribute("stroke-width", "9");
      c.setAttribute("class", cls);
      svg.append(c);
    }
    fill.setAttribute("stroke-linecap", "round");
    fill.setAttribute("stroke-dasharray", String(RING_LENGTH));
    fill.setAttribute("stroke-dashoffset", String(RING_LENGTH));
    fill.setAttribute("transform", "rotate(-90 50 50)");

    const dial = el("div", "temp-dial");
    const num = el("div", "temp-num-big");
    num.append(value, unit);
    dial.append(svg, num);
    const word = el("span", "temp-word");
    const text = el("div", "temp-text");
    text.append(el("span", "temp-name", name === "GPU" ? "Scheda video" : "Processore"), word);
    root.append(dial, text);
    return { root, value, word, fill, big };
  }

  private renderProfile(): void {
    if (!this.settings) return;
    for (const [id, b] of this.profileButtons) b.setAttribute("aria-pressed", String(id === this.settings.profile));
    this.profileText.textContent = PROFILES.find((p) => p.id === this.settings?.profile)?.description ?? "";
  }

  private buildRows(channels: FanChannelState[]): void {
    for (const c of channels) {
      const box = el("div", "fan-row");
      const name = el("div", "fan-name");
      name.append(el("strong", undefined, c.name), el("small", "muted", c.label || (ROLE[c.kind] ?? "")));
      const reading = el("span", "mono fan-reading");
      const status = el("span", "fan-status muted");

      const identify = el("button", "btn ghost", "Identifica");
      identify.type = "button";
      identify.title = "Porta questo connettore al massimo per 6 secondi: senti quali ventole girano più forte.";
      identify.addEventListener("click", () => {
        identify.disabled = true;
        identify.textContent = "Al massimo…";
        invoke("fans_identify", { channel: c.id })
          .catch((e) => {
            reportToLog("error", `fans_identify fallito: ${String(e)}`);
            this.setNotice(`Identificazione non riuscita: ${String(e)}`);
          })
          .finally(() =>
            window.setTimeout(() => {
              identify.disabled = false;
              identify.textContent = "Identifica";
            }, 6500),
          );
      });

      const select = el("select", "fan-mode");
      select.setAttribute("aria-label", `${c.name}: modo`);
      for (const mode of Object.keys(MODE_LABELS) as FanChannelMode[]) {
        const o = el("option", undefined, MODE_LABELS[mode]);
        o.value = mode;
        select.append(o);
      }
      select.value = this.settings?.channels[c.id]?.mode ?? "profile";

      const sliderRow = el("label", "fan-fixed");
      const slider = el("input");
      slider.type = "range";
      slider.min = String(c.floor);
      slider.max = "100";
      slider.step = "1";
      slider.value = String(this.settings?.channels[c.id]?.fixed ?? 60);
      const value = el("span", "value mono", `${slider.value}%`);
      sliderRow.append(slider, value);
      sliderRow.hidden = select.value !== "fixed";

      select.addEventListener("change", () => {
        const ch = this.settings?.channels[c.id];
        if (!ch) return;
        ch.mode = select.value as FanChannelMode;
        sliderRow.hidden = ch.mode !== "fixed";
        this.queueSave();
      });
      slider.addEventListener("input", () => {
        const ch = this.settings?.channels[c.id];
        if (!ch) return;
        ch.fixed = Number(slider.value);
        value.textContent = `${slider.value}%`;
        this.queueSave();
      });

      box.append(name, reading, status, identify, select, sliderRow);
      this.rowsBox.append(box);
      this.rows.set(c.id, { reading, status, slider, value, sliderRow, box });
    }
  }

  private updateRow(c: FanChannelState): void {
    const r = this.rows.get(c.id);
    if (!r) return;
    r.box.hidden = !c.connected; // i connettori vuoti non servono: compaiono se ci colleghi una ventola
    r.reading.textContent = c.connected ? `${c.rpm} giri/min · ${c.percent}%` : "—";
    r.status.textContent = c.stalled ? "Ferma: tornata in automatico" : c.controlled ? (c.target !== null && Math.abs(c.target - c.percent) >= 2 ? `Lucine · verso ${c.target}%` : "Lucine") : "BIOS";
    r.status.classList.toggle("alert", c.stalled);
  }

  private chooseProfile(id: FanProfile): void {
    if (!this.settings) return;
    this.settings.profile = id;
    this.renderProfile();
    this.queueSave();
  }

  private queueSave(): void {
    if (this.saveTimer !== undefined) window.clearTimeout(this.saveTimer);
    this.saveTimer = window.setTimeout(() => {
      this.saveTimer = undefined;
      if (!this.settings) return;
      invoke<FanState>("fans_set", { settings: this.settings })
        .then((s) => {
          this.apply({ ...s, settings: this.settings ?? s.settings });
          if (this.notice) this.setNotice("");
        })
        .catch((e) => {
          reportToLog("error", `fans_set fallito: ${String(e)}`);
          this.setNotice(`Impostazioni ventole non applicate: ${String(e)}`);
        });
    }, 250);
  }
}
