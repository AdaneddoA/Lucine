import { invoke } from "@tauri-apps/api/core";
import { el } from "./dom";
import { icon } from "./icons";
import { reportToLog } from "./log";
import type { LcdMedia, LcdPlacement, LcdSettings, LcdState, LcdTheme } from "./types";

const THEMES: { id: LcdTheme; label: string; hint: string }[] = [
  { id: "system", label: "Sistema", hint: "Ora, temperature e carico di CPU e scheda video" },
  { id: "clock", label: "Orologio", hint: "Ora e data in grande" },
  { id: "temps", label: "Temperature", hint: "Solo le temperature di CPU e GPU, enormi" },
  { id: "load", label: "Carico", hint: "Solo il carico di CPU e GPU, enorme" },
  { id: "rings", label: "Anelli", hint: "Due anelli di carico (fuori CPU azzurra, dentro GPU verde) attorno all'ora" },
  { id: "hottest", label: "Più caldo", hint: "Un anello gigante con la temperatura più alta" },
];

const ROTATIONS = [0, 90, 180, 270];
const MAX_ZOOM = 10;
const MAX_BYTES = 40 * 1024 * 1024;
const SIZE = 320;

/** Parte dell'immagine che si vede (stessa formula del programma che disegna lo schermo). */
function windowOf(p: LcdPlacement, iw: number, ih: number): { ws: number; x0: number; y0: number } {
  const ws = Math.min(iw, ih) / p.zoom;
  return { ws, x0: p.x * iw - ws / 2, y0: p.y * ih - ws / 2 };
}

/** Zoom minimo: l'immagine intera (con un po' di margine nero in più). */
function minZoom(iw: number, ih: number): number {
  return Math.min(Math.min(iw, ih) / Math.max(iw, ih), 1) * 0.5;
}

function fitZoom(iw: number, ih: number): number {
  return Math.min(iw, ih) / Math.max(iw, ih);
}

const clamp = (v: number, lo: number, hi: number): number => Math.min(hi, Math.max(lo, v));

function formatSize(bytes: number): string {
  return bytes >= 1_048_576 ? `${(bytes / 1_048_576).toFixed(1)} MB` : `${Math.max(1, Math.round(bytes / 1024))} KB`;
}

/** Pagina dello schermino del dissipatore: anteprima (e ritaglio dell'immagine), tema e aspetto. */
export class LcdPage {
  readonly root = el("section", "page");

  private settings: LcdSettings | null = null;
  private media: LcdMedia | null = null;

  // anteprima
  private canvas = el("canvas", "lcd-canvas");
  private dropHint = el("div", "lcd-drop", "Rilascia qui l'immagine");
  private status = el("p", "lcd-status");
  private editorBox = el("div", "lcd-editor");
  private zoomSlider = el("input");
  private zoomValue = el("span", "value mono");

  // comandi
  private themeButtons = new Map<LcdTheme, HTMLButtonElement>();
  private imageCard = el("div", "card");
  private imageBody = el("div", "lcd-image-body");
  private power = el("input", "switch");
  private brightness = el("input");
  private brightnessValue = el("span", "value mono");
  private rotationButtons = new Map<number, HTMLButtonElement>();
  private errorEl = el("p", "alert");
  /** Messaggio dell'ultima azione (riavvio, caricamento…): resta finché non se ne fa un'altra, non sparisce al prossimo aggiornamento. */
  private notice = "";
  private mediaProblem = "";
  private restartBtn = el("button", "btn ghost", "Riavvia");
  private fileInput = el("input");

  // immagine nell'editor
  private img: HTMLImageElement | null = null;
  private imgUrl: string | null = null;
  private imgKey = "";
  private imgLoading = false;
  private dirty = true;
  private raf: number | undefined;
  private timer: number | undefined;
  private saveTimer: number | undefined;
  private drag: { id: number; x: number; y: number } | null = null;
  private dragDepth = 0;
  /** Ultima modifica fatta dalla pagina: per un attimo non si rimpiazza con quanto letto dal programma. */
  private touchedAt = 0;

  constructor() {
    this.root.hidden = true;

    const head = el("header", "page-head");
    const badge = el("div", "page-icon");
    badge.append(icon("screen", 26));
    const titles = el("div", "page-titles");
    titles.append(el("h1", undefined, "Schermo"), el("p", "sub", "Lo schermino sul blocco pompa del dissipatore."));
    head.append(badge, titles);

    // ---- colonna sinistra: anteprima
    const previewCard = el("div", "card lcd-preview-card");
    previewCard.append(el("h2", "card-title", "Anteprima"));
    const stage = el("div", "lcd-stage");
    this.canvas.width = SIZE;
    this.canvas.height = SIZE;
    stage.append(this.canvas, this.dropHint);
    previewCard.append(stage, this.status);

    this.editorBox.hidden = true;
    const hint = el("p", "muted small", "Trascina l'immagine per spostarla, usa la rotella (o la barra) per ingrandire.");
    const zoomRow = el("label", "lcd-row");
    this.zoomSlider.type = "range";
    this.zoomSlider.min = "0";
    this.zoomSlider.max = "1000";
    this.zoomSlider.step = "1";
    this.zoomSlider.addEventListener("input", () => this.setZoomFromSlider());
    zoomRow.append(el("span", undefined, "Zoom"), this.zoomSlider, this.zoomValue);
    const fitRow = el("div", "btn-row");
    const fill = el("button", "btn ghost", "Riempi");
    fill.type = "button";
    fill.title = "L'immagine riempie tutto lo schermo (taglia i bordi).";
    fill.addEventListener("click", () => this.resetPlacement(false));
    const fit = el("button", "btn ghost", "Mostra tutta");
    fit.type = "button";
    fit.title = "Si vede l'immagine intera, con bordi neri se non è quadrata.";
    fit.addEventListener("click", () => this.resetPlacement(true));
    fitRow.append(fill, fit);
    this.editorBox.append(hint, zoomRow, fitRow);
    previewCard.append(this.editorBox);

    // ---- colonna destra: tema, immagine, aspetto
    const themeCard = el("div", "card");
    themeCard.append(el("h2", "card-title", "Cosa mostrare"));
    const themes = el("div", "lcd-themes");
    for (const t of THEMES) {
      const b = el("button", "lcd-theme");
      b.type = "button";
      b.append(el("strong", undefined, t.label), el("small", undefined, t.hint));
      b.addEventListener("click", () => this.chooseTheme(t.id));
      this.themeButtons.set(t.id, b);
      themes.append(b);
    }
    themeCard.append(themes);

    this.imageCard.append(el("h2", "card-title", "Immagine o GIF"), this.imageBody);

    const looksCard = el("div", "card");
    looksCard.append(el("h2", "card-title", "Aspetto"));
    const powerRow = el("div", "lcd-row lcd-power");
    const powerText = el("div", "power-text");
    powerText.append(el("strong", undefined, "Schermo acceso"), el("small", "muted", "Spento, torna il logo del produttore."));
    this.power.type = "checkbox";
    this.power.addEventListener("change", () => {
      if (!this.settings) return;
      this.settings.enabled = this.power.checked;
      this.queueSave();
    });
    powerRow.append(powerText, this.power);

    const brightRow = el("label", "lcd-row");
    this.brightness.type = "range";
    this.brightness.min = "10";
    this.brightness.max = "100";
    this.brightness.step = "5";
    this.brightness.addEventListener("input", () => {
      if (!this.settings) return;
      this.settings.brightness = Number(this.brightness.value);
      this.brightnessValue.textContent = `${this.settings.brightness}%`;
      this.dirty = true;
      this.queueSave();
    });
    brightRow.append(el("span", undefined, "Luminosità"), this.brightness, this.brightnessValue);

    const rotRow = el("div", "lcd-row lcd-rot");
    const seg = el("div", "lcd-seg");
    for (const r of ROTATIONS) {
      const b = el("button", undefined, `${r}°`);
      b.type = "button";
      b.addEventListener("click", () => {
        if (!this.settings) return;
        this.settings.rotation = r;
        this.renderSettings();
        this.dirty = true;
        this.queueSave();
      });
      this.rotationButtons.set(r, b);
      seg.append(b);
    }
    rotRow.append(el("span", undefined, "Orientamento"), seg);
    const restartRow = el("div", "lcd-row lcd-power");
    const restartText = el("div", "power-text");
    restartText.append(el("strong", undefined, "Riavvia schermo"), el("small", "muted", "Se non risponde o resta fermo sul logo."));
    this.restartBtn.type = "button";
    this.restartBtn.addEventListener("click", () => void this.restartScreen());
    restartRow.append(restartText, this.restartBtn);
    looksCard.append(powerRow, brightRow, rotRow, restartRow);

    const left = el("div", "lcd-col");
    left.append(previewCard, this.imageCard);
    const right = el("div", "lcd-col");
    right.append(themeCard, looksCard);
    const grid = el("div", "lcd-grid");
    grid.append(left, right);

    this.fileInput.type = "file";
    this.fileInput.accept = ".png,.jpg,.jpeg,.gif,.webp,.bmp,image/png,image/jpeg,image/gif,image/webp,image/bmp";
    this.fileInput.hidden = true;
    this.fileInput.addEventListener("change", () => {
      const f = this.fileInput.files?.[0];
      this.fileInput.value = "";
      if (f) void this.upload(f);
    });

    this.errorEl.setAttribute("role", "alert");
    this.root.append(head, grid, this.errorEl, this.fileInput);

    this.wireCanvas();
    this.wireDrop();
  }

  // -------------------------------------------------------------------------------------------
  // Ciclo di vita
  // -------------------------------------------------------------------------------------------

  /** Si aggiorna solo finché la pagina è visibile. */
  setVisible(visible: boolean): void {
    if (visible && this.timer === undefined) {
      void this.refresh();
      this.timer = window.setInterval(() => void this.refresh(), 1000);
      this.raf = requestAnimationFrame(() => this.frame());
    } else if (!visible && this.timer !== undefined) {
      window.clearInterval(this.timer);
      this.timer = undefined;
      if (this.raf !== undefined) cancelAnimationFrame(this.raf);
      this.raf = undefined;
      this.releaseImage();
    }
  }

  private get editing(): boolean {
    return this.settings?.theme === "image" && this.media !== null && this.img !== null && this.imgKey === this.mediaKey();
  }

  private mediaKey(): string {
    return this.media ? `${this.media.name}|${this.media.bytes}|${this.media.width}x${this.media.height}` : "";
  }

  private async refresh(): Promise<void> {
    try {
      this.apply(await invoke<LcdState>("lcd_state"));
      if (!this.editing) await this.drawRustPreview();
    } catch (e) {
      reportToLog("error", `lcd_state fallito: ${String(e)}`);
      this.mediaProblem = `Schermo non leggibile: ${String(e)}`;
      this.showError();
    }
  }

  private setNotice(text: string): void {
    this.notice = text;
    this.showError();
  }

  private showError(): void {
    this.errorEl.textContent = this.notice || this.mediaProblem;
  }

  private apply(state: LcdState): void {
    // Le impostazioni le decide la pagina (altrimenti la lettura periodica annullerebbe un trascinamento in corso).
    if (!this.settings || (this.saveTimer === undefined && Date.now() - this.touchedAt > 2000)) this.settings = state.settings;
    this.media = state.media;
    this.renderSettings();
    this.renderImageCard();
    this.renderStatus(state);
    if (this.settings.theme === "image" && this.media && this.imgKey !== this.mediaKey()) void this.loadImage();
    if (this.settings.theme !== "image") this.releaseImage();
    this.mediaProblem = state.media_error && this.settings.theme === "image" ? `Questa immagine non si riesce a usare: ${state.media_error}` : "";
    this.showError();
  }

  private renderStatus(state: LcdState): void {
    const s = this.settings;
    let text: string;
    let cls = "";
    if (!s?.enabled) text = "Spento";
    else if (state.connected) {
      text = `Collegato · ${state.model ?? ""}`;
      cls = "ok";
    } else {
      text = state.error ? `Non collegato: ${state.error}` : "Cerco lo schermo…";
      cls = "bad";
    }
    this.status.textContent = text;
    this.status.className = `lcd-status ${cls}`;
  }

  private renderSettings(): void {
    const s = this.settings;
    if (!s) return;
    for (const [id, b] of this.themeButtons) b.setAttribute("aria-pressed", String(id === s.theme));
    this.power.checked = s.enabled;
    this.brightness.value = String(s.brightness);
    this.brightnessValue.textContent = `${s.brightness}%`;
    for (const [r, b] of this.rotationButtons) b.setAttribute("aria-pressed", String(r === s.rotation));
    this.canvas.style.filter = this.editing ? `brightness(${s.brightness / 100})` : "";
    this.canvas.style.transform = this.editing && s.rotation ? `rotate(${s.rotation}deg)` : "";
    this.canvas.classList.toggle("editable", this.editing);
    this.editorBox.hidden = !this.editing;
    if (this.editing && this.media) this.syncZoomSlider();
  }

  private renderImageCard(): void {
    const showing = this.settings?.theme === "image";
    this.imageCard.classList.toggle("is-active", showing);
    const key = `${this.mediaKey()}|${showing}`;
    if (this.imageBody.dataset.key === key && this.imageBody.childElementCount > 0) return;
    this.imageBody.dataset.key = key;
    this.imageBody.replaceChildren();
    const m = this.media;
    if (!m) {
      const zone = el("button", "lcd-zone");
      zone.type = "button";
      zone.append(el("strong", undefined, "Trascina qui un'immagine o una GIF"));
      zone.addEventListener("click", () => this.fileInput.click());
      this.imageBody.append(zone);
      return;
    }
    const info = el("div", "lcd-file");
    info.append(el("strong", undefined, m.name), el("small", "muted", `${m.width}×${m.height} · ${formatSize(m.bytes)}${m.animated ? " · GIF animata" : ""}`));
    const row = el("div", "btn-row");
    const change = el("button", "btn ghost", "Cambia…");
    change.type = "button";
    change.addEventListener("click", () => this.fileInput.click());
    const remove = el("button", "btn ghost danger", "Rimuovi");
    remove.type = "button";
    remove.addEventListener("click", () => void this.removeMedia());
    row.append(change, remove);
    if (!showing) {
      const use = el("button", "btn", "Mostra sullo schermo");
      use.type = "button";
      use.addEventListener("click", () => this.chooseTheme("image"));
      row.prepend(use);
    }
    this.imageBody.append(info, row, el("p", "muted small", "Puoi anche trascinare un nuovo file sull'anteprima."));
  }

  // -------------------------------------------------------------------------------------------
  // Impostazioni
  // -------------------------------------------------------------------------------------------

  private async restartScreen(): Promise<void> {
    if (this.restartBtn.disabled) return;
    this.restartBtn.disabled = true;
    this.restartBtn.textContent = "Riavvio…";
    this.setNotice("");
    try {
      this.apply(await invoke<LcdState>("lcd_restart"));
    } catch (e) {
      reportToLog("error", `lcd_restart fallito: ${String(e)}`);
      this.setNotice(`Schermo non riavviato: ${String(e)}`);
    } finally {
      this.restartBtn.disabled = false;
      this.restartBtn.textContent = "Riavvia";
    }
  }

  private chooseTheme(id: LcdTheme): void {
    if (!this.settings) return;
    if (id === "image" && !this.media) return; // nessuna immagine da mostrare
    this.settings.theme = id;
    this.renderSettings();
    this.dirty = true;
    if (id === "image") void this.loadImage();
    this.queueSave();
  }

  private queueSave(): void {
    this.touchedAt = Date.now();
    if (this.saveTimer !== undefined) window.clearTimeout(this.saveTimer);
    this.saveTimer = window.setTimeout(() => {
      this.saveTimer = undefined;
      if (!this.settings) return;
      invoke<LcdState>("lcd_set", { settings: this.settings })
        .then(() => this.notice && this.setNotice(""))
        .catch((e) => {
          reportToLog("error", `lcd_set fallito: ${String(e)}`);
          this.setNotice(`Impostazioni schermo non applicate: ${String(e)}`);
        });
    }, 250);
  }

  // -------------------------------------------------------------------------------------------
  // Caricamento dei file
  // -------------------------------------------------------------------------------------------

  private async upload(file: File): Promise<void> {
    if (file.size > MAX_BYTES) {
      this.setNotice(`File troppo grande (${formatSize(file.size)}): il massimo è ${formatSize(MAX_BYTES)}.`);
      return;
    }
    this.setNotice("Carico l'immagine…");
    try {
      const bytes = await file.arrayBuffer();
      const state = await invoke<LcdState>("lcd_set_media", bytes, { headers: { "x-file-name": encodeURIComponent(file.name) } });
      this.setNotice("");
      this.saveTimer = undefined;
      this.settings = state.settings;
      this.imgKey = "";
      this.apply(state);
      this.dirty = true;
    } catch (e) {
      reportToLog("error", `lcd_set_media fallito: ${String(e)}`);
      this.setNotice(`Immagine non caricata: ${String(e)}`);
    }
  }

  private async removeMedia(): Promise<void> {
    this.setNotice("");
    try {
      const state = await invoke<LcdState>("lcd_clear_media");
      this.saveTimer = undefined;
      this.settings = state.settings;
      this.releaseImage();
      this.apply(state);
    } catch (e) {
      reportToLog("error", `lcd_clear_media fallito: ${String(e)}`);
      this.setNotice(`Immagine non rimossa: ${String(e)}`);
    }
  }

  private async loadImage(): Promise<void> {
    const m = this.media;
    if (!m || this.imgLoading || this.imgKey === this.mediaKey()) return;
    this.imgLoading = true;
    const key = this.mediaKey();
    try {
      const raw = await invoke<ArrayBuffer>("lcd_media_file");
      const url = URL.createObjectURL(new Blob([raw], { type: m.mime }));
      const img = new Image();
      img.src = url;
      await img.decode();
      this.releaseImage();
      this.img = img;
      this.imgUrl = url;
      this.imgKey = key;
      this.dirty = true;
      this.renderSettings();
    } catch (e) {
      reportToLog("error", `immagine dello schermo non mostrata: ${String(e)}`);
      this.setNotice(`Anteprima dell'immagine non disponibile: ${String(e)}`);
    } finally {
      this.imgLoading = false;
    }
  }

  private releaseImage(): void {
    if (this.imgUrl) URL.revokeObjectURL(this.imgUrl);
    this.img = null;
    this.imgUrl = null;
    this.imgKey = "";
    this.canvas.style.transform = "";
    this.canvas.style.filter = "";
    this.canvas.classList.remove("editable");
  }

  private wireDrop(): void {
    const hasFiles = (e: DragEvent): boolean => Array.from(e.dataTransfer?.types ?? []).includes("Files");
    this.root.addEventListener("dragenter", (e) => {
      if (!hasFiles(e)) return;
      e.preventDefault();
      this.dragDepth++;
      this.root.classList.add("dropping");
    });
    this.root.addEventListener("dragover", (e) => {
      if (!hasFiles(e)) return;
      e.preventDefault();
      if (e.dataTransfer) e.dataTransfer.dropEffect = "copy";
    });
    this.root.addEventListener("dragleave", (e) => {
      if (!hasFiles(e)) return;
      this.dragDepth = Math.max(0, this.dragDepth - 1);
      if (this.dragDepth === 0) this.root.classList.remove("dropping");
    });
    this.root.addEventListener("drop", (e) => {
      if (!hasFiles(e)) return;
      e.preventDefault();
      this.dragDepth = 0;
      this.root.classList.remove("dropping");
      const f = e.dataTransfer?.files?.[0];
      if (f) void this.upload(f);
    });
  }

  // -------------------------------------------------------------------------------------------
  // Ritaglio (trascinare e ingrandire)
  // -------------------------------------------------------------------------------------------

  private wireCanvas(): void {
    this.canvas.addEventListener("pointerdown", (e) => {
      if (!this.editing) return;
      this.canvas.setPointerCapture(e.pointerId);
      this.drag = { id: e.pointerId, x: e.clientX, y: e.clientY };
      this.canvas.classList.add("grabbing");
    });
    this.canvas.addEventListener("pointermove", (e) => {
      if (!this.drag || this.drag.id !== e.pointerId || !this.settings || !this.media) return;
      const [dx, dy] = this.toCanvasVector(e.clientX - this.drag.x, e.clientY - this.drag.y);
      this.drag.x = e.clientX;
      this.drag.y = e.clientY;
      const p = this.settings.placement;
      const { ws } = windowOf(p, this.media.width, this.media.height);
      const rect = this.canvas.getBoundingClientRect();
      const k = ws / rect.width; // pixel dell'immagine per pixel mostrato
      p.x = clamp(p.x - (dx * k) / this.media.width, 0, 1);
      p.y = clamp(p.y - (dy * k) / this.media.height, 0, 1);
      this.dirty = true;
      this.queueSave();
    });
    const end = (e: PointerEvent): void => {
      if (this.drag?.id === e.pointerId) this.drag = null;
      this.canvas.classList.remove("grabbing");
    };
    this.canvas.addEventListener("pointerup", end);
    this.canvas.addEventListener("pointercancel", end);
    this.canvas.addEventListener(
      "wheel",
      (e) => {
        if (!this.editing || !this.settings || !this.media) return;
        e.preventDefault();
        const [cx, cy] = this.pointerToCanvas(e.clientX, e.clientY);
        this.zoomAround(this.settings.placement.zoom * Math.exp(-e.deltaY * 0.0015), cx, cy);
      },
      { passive: false },
    );
  }

  /** Un movimento sullo schermo, riportato nel sistema dell'immagine (che può essere ruotata). */
  private toCanvasVector(dx: number, dy: number): [number, number] {
    switch (this.settings?.rotation ?? 0) {
      case 90:
        return [dy, -dx];
      case 180:
        return [-dx, -dy];
      case 270:
        return [-dy, dx];
      default:
        return [dx, dy];
    }
  }

  /** Dal punto del mouse al punto corrispondente nel disegno (0..SIZE). */
  private pointerToCanvas(clientX: number, clientY: number): [number, number] {
    const rect = this.canvas.getBoundingClientRect();
    const [u, v] = this.toCanvasVector(clientX - (rect.left + rect.width / 2), clientY - (rect.top + rect.height / 2));
    return [SIZE / 2 + (u * SIZE) / rect.width, SIZE / 2 + (v * SIZE) / rect.height];
  }

  /** Cambia lo zoom tenendo fermo il punto (cx, cy) del disegno. */
  private zoomAround(newZoom: number, cx: number, cy: number): void {
    if (!this.settings || !this.media) return;
    const { width: iw, height: ih } = this.media;
    const p = this.settings.placement;
    const zoom = clamp(newZoom, minZoom(iw, ih), MAX_ZOOM);
    const before = windowOf(p, iw, ih);
    const sx = before.x0 + (cx / SIZE) * before.ws;
    const sy = before.y0 + (cy / SIZE) * before.ws;
    const ws = Math.min(iw, ih) / zoom;
    p.zoom = zoom;
    p.x = clamp((sx - (cx / SIZE) * ws + ws / 2) / iw, 0, 1);
    p.y = clamp((sy - (cy / SIZE) * ws + ws / 2) / ih, 0, 1);
    this.dirty = true;
    this.syncZoomSlider();
    this.queueSave();
  }

  private setZoomFromSlider(): void {
    if (!this.media) return;
    const lo = minZoom(this.media.width, this.media.height);
    const t = Number(this.zoomSlider.value) / 1000;
    this.zoomAround(lo * Math.pow(MAX_ZOOM / lo, t), SIZE / 2, SIZE / 2);
  }

  private syncZoomSlider(): void {
    if (!this.media || !this.settings) return;
    const lo = minZoom(this.media.width, this.media.height);
    const t = Math.log(this.settings.placement.zoom / lo) / Math.log(MAX_ZOOM / lo);
    this.zoomSlider.value = String(Math.round(clamp(t, 0, 1) * 1000));
    this.zoomValue.textContent = `${Math.round(this.settings.placement.zoom * 100)}%`;
  }

  private resetPlacement(wholeImage: boolean): void {
    if (!this.settings || !this.media) return;
    this.settings.placement = { zoom: wholeImage ? fitZoom(this.media.width, this.media.height) : 1, x: 0.5, y: 0.5 };
    this.dirty = true;
    this.syncZoomSlider();
    this.queueSave();
  }

  // -------------------------------------------------------------------------------------------
  // Disegno
  // -------------------------------------------------------------------------------------------

  private frame(): void {
    if (this.timer === undefined) return;
    this.raf = requestAnimationFrame(() => this.frame());
    if (!this.editing || !this.img || !this.settings || !this.media) return;
    if (!this.dirty && !this.media.animated) return;
    this.dirty = false;
    const ctx = this.canvas.getContext("2d");
    if (!ctx) return;
    if (this.canvas.width !== SIZE) {
      this.canvas.width = SIZE;
      this.canvas.height = SIZE;
    }
    const { ws, x0, y0 } = windowOf(this.settings.placement, this.media.width, this.media.height);
    ctx.fillStyle = "#000";
    ctx.fillRect(0, 0, SIZE, SIZE);
    ctx.imageSmoothingQuality = "high";
    // La parte della finestra che esce dall'immagine resta nera, come sullo schermo vero.
    const sx = Math.max(0, x0);
    const sy = Math.max(0, y0);
    const ex = Math.min(this.media.width, x0 + ws);
    const ey = Math.min(this.media.height, y0 + ws);
    if (ex > sx && ey > sy) {
      const k = SIZE / ws;
      ctx.drawImage(this.img, sx, sy, ex - sx, ey - sy, (sx - x0) * k, (sy - y0) * k, (ex - sx) * k, (ey - sy) * k);
    }
  }

  /** Quello che il programma sta mandando allo schermo (temi Sistema e Orologio). */
  private async drawRustPreview(): Promise<void> {
    const raw = await invoke<ArrayBuffer>("lcd_preview");
    if (raw.byteLength < 4 || this.editing) return;
    const view = new DataView(raw);
    const w = view.getUint16(0, true);
    const h = view.getUint16(2, true);
    const rgb = new Uint8Array(raw, 4);
    if (rgb.length !== w * h * 3) return;
    const ctx = this.canvas.getContext("2d");
    if (!ctx) return;
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w;
      this.canvas.height = h;
    }
    const out = ctx.createImageData(w, h);
    for (let i = 0, j = 0; i < rgb.length; i += 3, j += 4) {
      out.data[j] = rgb[i];
      out.data[j + 1] = rgb[i + 1];
      out.data[j + 2] = rgb[i + 2];
      out.data[j + 3] = 255;
    }
    ctx.putImageData(out, 0, 0);
  }
}
