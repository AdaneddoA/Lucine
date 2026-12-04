import { invoke } from "@tauri-apps/api/core";
import { el } from "./dom";
import { type IconName, icon } from "./icons";
import { reportToLog } from "./log";
import type { DeviceSettings, DeviceState, EffectInfo, Frame, Rgb } from "./types";

const toHex = (c: Rgb): string => "#" + c.map((v) => v.toString(16).padStart(2, "0")).join("");
const fromHex = (h: string): Rgb => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16)) as Rgb;

/** Legge un codice colore scritto a mano: "#ff0050", "FF0050" o "f05". `null` se non è valido. */
function parseHex(text: string): Rgb | null {
  let h = text.trim().replace(/^#/, "");
  if (/^[0-9a-fA-F]{3}$/.test(h)) h = [...h].map((c) => c + c).join("");
  if (!/^[0-9a-fA-F]{6}$/.test(h)) return null;
  return fromHex("#" + h);
}

interface Row {
  node: HTMLElement;
  visible: (fx: EffectInfo) => boolean;
}

/** La pagina di un componente: anteprima dal vivo, scelta dell'effetto e parametri. */
export class DevicePage {
  readonly root = el("section", "page");

  private settings: DeviceSettings | null;
  private frame: Frame | null = null;
  private canvas: HTMLCanvasElement | null = null;
  private statusEl: HTMLElement | null = null;
  private powerHint: HTMLElement | null = null;
  private powerInput: HTMLInputElement | null = null;
  private errorEl: HTMLElement | null = null;
  private adminBtn: HTMLButtonElement | null = null;
  private installBtn: HTMLButtonElement | null = null;

  private drawQueued = false;
  private timer: number | undefined;
  private inFlight = 0;

  constructor(
    private readonly device: DeviceState,
    private readonly effects: EffectInfo[],
    iconName: IconName,
    private readonly onLive: (live: boolean) => void,
  ) {
    this.settings = device.settings;
    this.root.hidden = true;
    this.root.append(this.buildHead(iconName));
    if (device.ready && this.settings) this.buildReady(this.settings);
    else this.buildPlanned();
  }

  /** La pagina viene sostituita (dopo un preset): niente invii pendenti con i vecchi valori. */
  dispose(): void {
    if (this.timer !== undefined) window.clearTimeout(this.timer);
    this.timer = undefined;
    this.settings = null;
  }

  // --- intestazione (uguale per tutti i componenti) ---

  private buildHead(iconName: IconName): HTMLElement {
    const head = el("header", "page-head");
    const badge = el("div", "page-icon");
    badge.append(icon(iconName, 26));
    const titles = el("div", "page-titles");
    titles.append(el("h1", undefined, this.device.name), el("p", "sub", this.device.subtitle));
    head.append(badge, titles);

    if (this.device.ready && this.settings) {
      const power = el("label", "power");
      const text = el("span", "power-text");
      this.powerHint = el("small", undefined, "Solo anteprima");
      const alwaysSynced = this.device.sync_with !== null && !this.device.sync_optional;
      const label = alwaysSynced ? "Sincronizza con la scheda madre" : "Applica ai LED";
      text.append(el("strong", undefined, label), this.powerHint);
      this.powerInput = el("input", "switch");
      this.powerInput.type = "checkbox";
      this.powerInput.setAttribute("role", "switch");
      this.powerInput.checked = this.settings.enabled;
      this.powerInput.addEventListener("change", () => {
        if (!this.settings || !this.powerInput) return;
        this.settings.enabled = this.powerInput.checked;
        this.setError("");
        this.changed();
      });
      power.append(text, this.powerInput);
      head.append(power);
    } else {
      head.append(el("span", "pill soon", "In arrivo"));
    }
    return head;
  }

  // --- componente non ancora supportato ---

  private buildPlanned(): void {
    const card = el("div", "card empty");
    const mark = el("div", "empty-mark");
    mark.append(icon("spark", 28));
    card.append(mark, el("h2", undefined, "Driver in sviluppo"), el("p", "muted", this.device.note));
    this.root.append(card);
  }

  // --- componente pronto ---

  private buildReady(settings: DeviceSettings): void {
    const preview = el("div", "card preview-card");
    this.canvas = el("canvas", "preview");
    this.statusEl = el("p", "status mono", "In attesa del motore…");
    preview.append(this.canvas, this.statusEl);

    // Un componente sincronizzato non ha effetti suoi: segue quello di un altro componente.
    // Se la sincronizzazione è opzionale, resta l'editor ma si spegne mentre il flag è acceso.
    const cols = el("div", "cols");
    let syncCard: HTMLElement | null = null;
    if (this.device.brightness_only) {
      cols.append(this.buildBrightness(settings));
    } else if (this.device.sync_with && this.device.sync_optional) {
      cols.append(this.buildEffects(settings), this.buildParams(settings));
      cols.classList.toggle("is-synced", settings.sync);

      syncCard = el("div", "card");
      const row = el("label", "power setting-row");
      const text = el("span", "power-text");
      text.append(
        el("strong", undefined, "Sincronizza con la scheda madre"),
        el("small", undefined, "Copia l'effetto e i colori scelti nella pagina della scheda madre. Spento, usa quelli di questa pagina."),
      );
      const toggle = el("input", "switch");
      toggle.type = "checkbox";
      toggle.setAttribute("role", "switch");
      toggle.checked = settings.sync;
      toggle.addEventListener("change", () => {
        settings.sync = toggle.checked;
        cols.classList.toggle("is-synced", settings.sync);
        this.changed();
      });
      row.append(text, toggle);
      syncCard.append(row);
    } else if (this.device.sync_with) {
      const note = el("div", "card");
      note.append(
        el("h2", undefined, "Segue la scheda madre"),
        el(
          "p",
          "muted",
          "Con l'interruttore acceso, i LED della tastiera copiano l'effetto e i colori scelti nella pagina della scheda madre. " +
            "Con l'interruttore spento la tastiera torna alle sue impostazioni di prima, quelle del suo programma.",
        ),
      );
      cols.append(note);
    } else {
      cols.append(this.buildEffects(settings), this.buildParams(settings));
    }

    this.errorEl = el("p", "alert");
    this.errorEl.setAttribute("role", "alert");

    this.adminBtn = el("button", "btn", "Riavvia Lucine come amministratore");
    this.adminBtn.type = "button";
    this.adminBtn.hidden = true;
    this.adminBtn.addEventListener("click", () => {
      invoke("relaunch_as_admin").catch((e) => {
        reportToLog("error", `relaunch_as_admin fallito: ${String(e)}`);
        this.setError(`Riavvio non riuscito: ${String(e)}`);
      });
    });

    this.installBtn = el("button", "btn", "Installa il componente per la RAM (incorporato in Lucine)");
    this.installBtn.type = "button";
    this.installBtn.hidden = true;
    this.installBtn.addEventListener("click", () => {
      if (!this.installBtn) return;
      this.installBtn.disabled = true;
      this.setError("Installazione in corso: conferma la richiesta di Windows…");
      invoke("install_pawnio")
        .then(() => this.setError("Componente installato. Riaccendi l'interruttore."))
        .catch((e) => {
          reportToLog("error", `install_pawnio fallito: ${String(e)}`);
          this.setError(`Installazione non riuscita: ${String(e)}`);
        })
        .finally(() => {
          if (this.installBtn) this.installBtn.disabled = false;
        });
    });

    this.root.append(preview);
    if (syncCard) this.root.append(syncCard);
    this.root.append(cols);
    if (settings.strip_leds.length > 0) this.root.append(this.buildStrips(settings));
    this.root.append(this.errorEl, this.installBtn, this.adminBtn);

    new ResizeObserver(() => this.queueDraw()).observe(this.canvas);
  }

  private currentEffect(): EffectInfo {
    const id = this.settings?.effect;
    return this.effects.find((e) => e.id === id) ?? this.effects[0];
  }

  private rows: Row[] = [];
  private fxButtons = new Map<string, HTMLButtonElement>();
  private fxDescription = el("p", "muted fx-desc");

  private refreshControls(): void {
    const fx = this.currentEffect();
    this.fxDescription.textContent = fx.description;
    for (const [id, b] of this.fxButtons) b.setAttribute("aria-pressed", String(id === fx.id));
    for (const r of this.rows) r.node.hidden = !r.visible(fx);
  }

  private buildEffects(settings: DeviceSettings): HTMLElement {
    const card = el("div", "card");
    card.append(el("h2", "card-title", "Effetto"));
    const grid = el("div", "fx-grid");
    for (const fx of this.effects) {
      const b = el("button", "fx", fx.name);
      b.type = "button";
      b.addEventListener("click", () => {
        settings.effect = fx.id;
        this.refreshControls();
        this.changed();
      });
      this.fxButtons.set(fx.id, b);
      grid.append(b);
    }
    card.append(grid, this.fxDescription);
    return card;
  }

  /** Componenti con un solo LED verde (il mouse): c'è solo la luminosità. */
  private buildBrightness(settings: DeviceSettings): HTMLElement {
    const p = settings.params;
    const card = el("div", "card");
    card.append(el("h2", "card-title", "Luminosità"));
    const row = this.slider("Luminosità", 0, 1, 0.01, () => p.brightness, (v) => (p.brightness = v), (v) => `${Math.round(v * 100)}%`, () => true);
    const box = el("div", "rows");
    box.append(row.node);
    card.append(box, el("p", "muted hint", "Questo mouse ha un solo LED, sempre verde: se ne regola solo la luminosità."));
    return card;
  }

  private buildParams(settings: DeviceSettings): HTMLElement {
    const p = settings.params;
    const card = el("div", "card");
    card.append(el("h2", "card-title", "Parametri"));
    this.rows = [
      this.slider("Velocità", 0.1, 4, 0.05, () => p.speed, (v) => (p.speed = v), (v) => `${v.toFixed(2)}×`, () => true),
      this.slider("Luminosità", 0, 1, 0.01, () => p.brightness, (v) => (p.brightness = v), (v) => `${Math.round(v * 100)}%`, () => true),
      this.slider("Dimensione", 0.2, 3, 0.05, () => p.scale, (v) => (p.scale = v), (v) => `${v.toFixed(2)}×`, (fx) => fx.uses_scale),
      this.color("Colore 1", () => p.color_a, (c) => (p.color_a = c), (fx) => fx.uses_color_a),
      this.color("Colore 2", () => p.color_b, (c) => (p.color_b = c), (fx) => fx.uses_color_b),
    ];
    const box = el("div", "rows");
    box.append(...this.rows.map((r) => r.node));
    card.append(box);
    this.refreshControls();
    return card;
  }

  private slider(label: string, min: number, max: number, step: number, get: () => number, set: (v: number) => void, format: (v: number) => string, visible: (fx: EffectInfo) => boolean): Row {
    const node = el("label", "row");
    const input = el("input");
    input.type = "range";
    input.min = String(min);
    input.max = String(max);
    input.step = String(step);
    input.value = String(get());
    const value = el("span", "value mono", format(get()));
    input.addEventListener("input", () => {
      const v = Number(input.value);
      set(v);
      value.textContent = format(v);
      this.changed();
    });
    node.append(el("span", "row-label", label), input, value);
    return { node, visible };
  }

  private color(label: string, get: () => Rgb, set: (c: Rgb) => void, visible: (fx: EffectInfo) => boolean): Row {
    // Riquadro del selettore di Windows + campo con il codice esadecimale, collegati tra loro.
    const node = el("div", "row");
    const picker = el("input");
    picker.type = "color";
    picker.value = toHex(get());
    picker.setAttribute("aria-label", `${label}: selettore`);

    const hex = el("input", "hex mono");
    hex.type = "text";
    hex.value = toHex(get()).toUpperCase();
    hex.maxLength = 7;
    hex.spellcheck = false;
    hex.autocomplete = "off";
    hex.setAttribute("aria-label", `${label}: codice esadecimale`);
    hex.placeholder = "#RRGGBB";

    picker.addEventListener("input", () => {
      hex.value = picker.value.toUpperCase();
      hex.removeAttribute("aria-invalid");
      set(fromHex(picker.value));
      this.changed();
    });
    hex.addEventListener("input", () => {
      const parsed = parseHex(hex.value);
      if (parsed === null) {
        hex.setAttribute("aria-invalid", "true");
        return;
      }
      hex.removeAttribute("aria-invalid");
      picker.value = toHex(parsed);
      set(parsed);
      this.changed();
    });
    // Uscendo dal campo si rimette il valore valido (anche se era scritto a metà).
    hex.addEventListener("blur", () => {
      hex.value = toHex(get()).toUpperCase();
      hex.removeAttribute("aria-invalid");
    });

    const field = el("div", "color-field");
    field.append(picker, hex);
    node.append(el("span", "row-label", label), field, el("span"));
    return { node, visible };
  }

  private buildStrips(settings: DeviceSettings): HTMLElement {
    const card = el("div", "card");
    card.append(el("h2", "card-title", "Strisce LED"));
    const box = el("div", "counts");
    this.device.strip_names.forEach((name, i) => {
      const label = el("label", "count");
      const input = el("input");
      input.type = "number";
      input.min = "1";
      input.max = "200";
      input.value = String(settings.strip_leds[i]);
      input.addEventListener("change", () => {
        const n = Math.min(200, Math.max(1, Math.round(Number(input.value)) || 1));
        input.value = String(n);
        settings.strip_leds[i] = n;
        this.changed();
      });
      label.append(el("span", undefined, `LED su ${name}`), input);
      box.append(label);
    });
    card.append(box);
    if (this.device.strip_default_note) card.append(el("p", "muted hint", this.device.strip_default_note));
    return card;
  }

  // --- invio delle modifiche al motore (throttled, per gli slider) ---

  /** Mostra un errore; se dipende dai permessi, offre il riavvio come amministratore. */
  private setError(text: string): void {
    if (this.errorEl) this.errorEl.textContent = text;
    if (this.adminBtn) this.adminBtn.hidden = !text.includes("amministratore");
    if (this.installBtn) this.installBtn.hidden = !text.includes("PawnIO non è installato");
  }

  private changed(): void {
    if (this.timer === undefined) this.timer = window.setTimeout(() => void this.flush(), 40);
  }

  private async flush(): Promise<void> {
    this.timer = undefined;
    if (!this.settings) return;
    this.inFlight++;
    try {
      const next = await invoke<DeviceState>("engine_set", { device: this.device.id, settings: this.settings });
      this.device.layout = next.layout;
      this.queueDraw();
    } catch (e) {
      reportToLog("error", `engine_set(${this.device.id}) fallito: ${String(e)}`);
      this.setError(`Impostazioni non applicate: ${String(e)}`);
    } finally {
      this.inFlight--;
    }
  }

  // --- fotogrammi dal motore ---

  onFrame(f: Frame): void {
    this.frame = f;
    this.onLive(f.sending);

    if (this.statusEl) {
      this.statusEl.textContent = f.sending
        ? `${f.fps.toFixed(0)} fps · i LED stanno ricevendo l'effetto`
        : `${f.fps.toFixed(0)} fps · solo anteprima`;
    }
    if (this.powerHint) this.powerHint.textContent = f.sending ? "Attivo" : "Solo anteprima";
    if (f.error !== null) this.setError(f.error);

    // Se il motore ha spento il componente (errore), l'interruttore lo deve riflettere.
    if (this.settings && this.powerInput && this.inFlight === 0 && this.timer === undefined && f.enabled !== this.settings.enabled) {
      this.settings.enabled = f.enabled;
      this.powerInput.checked = f.enabled;
    }
    this.queueDraw();
  }

  // --- disegno dell'anteprima ---

  /** Da chiamare quando la pagina diventa visibile: il canvas nascosto non ha dimensioni. */
  redraw(): void {
    this.queueDraw();
  }

  private queueDraw(): void {
    if (this.drawQueued || this.root.hidden) return;
    this.drawQueued = true;
    requestAnimationFrame(() => {
      this.drawQueued = false;
      this.draw();
    });
  }

  private draw(): void {
    const canvas = this.canvas;
    const ctx = canvas?.getContext("2d");
    if (!canvas || !ctx) return;

    const rect = canvas.getBoundingClientRect();
    const dpr = window.devicePixelRatio || 1;
    const w = Math.round(rect.width * dpr);
    const h = Math.round(rect.height * dpr);
    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = w;
      canvas.height = h;
    }
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, rect.width, rect.height);

    const css = getComputedStyle(document.documentElement);
    const outline = css.getPropertyValue("--led-ring").trim() || "#444";
    const muted = css.getPropertyValue("--muted").trim() || "#888";
    const pad = 30;
    const innerW = rect.width - pad * 2;
    const innerH = rect.height - pad * 2;
    const layout = this.device.layout;
    const colors = this.frame?.colors ?? [];

    const zoneSizes = new Map<string, number>();
    for (const led of layout) zoneSizes.set(led.zone, (zoneSizes.get(led.zone) ?? 0) + 1);
    const longest = Math.max(1, ...zoneSizes.values());
    const stripRadius = Math.max(1.6, Math.min(5.5, (innerW / longest) * 0.42));

    ctx.font = "12px system-ui, sans-serif";
    ctx.textBaseline = "bottom";
    const labelled = new Set<string>();

    layout.forEach((led, i) => {
      const x = pad + led.x * innerW;
      const y = pad + led.y * innerH;
      const single = (zoneSizes.get(led.zone) ?? 0) === 1;
      const r = single ? 10 : stripRadius;

      if (!labelled.has(led.zone)) {
        labelled.add(led.zone);
        ctx.fillStyle = muted;
        if (single) {
          ctx.textAlign = led.x < 0.5 ? "left" : "right";
          ctx.fillText(led.zone, led.x < 0.5 ? pad : rect.width - pad, y - 18);
        } else {
          ctx.textAlign = "left";
          ctx.fillText(`${led.zone} · ${zoneSizes.get(led.zone)} LED`, pad, y - 14);
        }
      }

      ctx.beginPath();
      ctx.arc(x, y, r, 0, Math.PI * 2);
      ctx.fillStyle = `rgb(${colors[i * 3] ?? 0}, ${colors[i * 3 + 1] ?? 0}, ${colors[i * 3 + 2] ?? 0})`;
      ctx.fill();
      ctx.strokeStyle = outline;
      ctx.lineWidth = 1;
      ctx.stroke();
    });
  }
}
