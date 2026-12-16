interface Drag {
  id: number;
  x: number;
  y: number;
  moved: boolean;
}

/** Navigation owns only the stage transform and the zoom readout. Lit owns the graph. */
export class GraphViewport {
  private wrap!: HTMLElement;
  private stage!: HTMLElement;
  private level!: HTMLElement;
  private resize?: ResizeObserver;
  private graph?: {width: number; height: number};
  private followFit = true;
  private x = 0;
  private y = 0;
  private scale = 1;
  private frame: number | null = null;
  private drag?: Drag;

  connect(wrap: HTMLElement) {
    this.wrap = wrap;
    this.stage = wrap.querySelector('.canvas-stage')!;
    this.level = wrap.querySelector('.zoom-level')!;
    this.resize = new ResizeObserver(() => {
      if (this.followFit) this.fit();
    });
    this.resize.observe(wrap);
    this.schedule();
  }

  disconnect() {
    this.resize?.disconnect();
    this.endDrag();
    if (this.frame !== null) cancelAnimationFrame(this.frame);
    this.frame = null;
  }

  // Input may arrive several times per frame. Accumulate every delta, but
  // commit only the final transform and never schedule a graph render.
  private schedule() {
    this.frame ??= requestAnimationFrame(this.paint);
  }

  private paint = () => {
    this.frame = null;
    this.stage.style.transform = `translate(${this.x}px, ${this.y}px) scale(${this.scale})`;
    const label = Math.round(this.scale * 100) + '%';
    if (this.level.textContent !== label) this.level.textContent = label;
  };

  setGraph({width, height}: {width: number; height: number}, reset: boolean) {
    this.graph = {width, height};
    if (reset || this.followFit) this.fit();
  }

  fit = () => {
    if (!this.graph) return;
    const {clientWidth: w, clientHeight: h} = this.wrap;
    if (!w || !h) return;
    this.followFit = true;
    const {width, height} = this.graph;
    this.scale = Math.max(0.2, Math.min(1, (w - 48) / width, (h - 48) / height));
    this.x = Math.round((w - width * this.scale) / 2);
    this.y = Math.round((h - height * this.scale) / 2);
    this.schedule();
  };

  reveal({x, w}: {x: number; w: number}) {
    if (this.followFit) return;
    const left = x * this.scale + this.x;
    const right = left + w * this.scale;
    this.x += Math.max(24 - left, Math.min(0, this.wrap.clientWidth - 30 - right));
    this.schedule();
  }

  private zoomAt(scale: number, x: number, y: number) {
    const next = Math.max(0.18, Math.min(2.5, scale));
    if (next === this.scale) return;
    this.followFit = false;
    const ratio = next / this.scale;
    this.x = x - (x - this.x) * ratio;
    this.y = y - (y - this.y) * ratio;
    this.scale = next;
    this.schedule();
  }

  zoomCenter(factor?: number) {
    this.zoomAt(factor ? this.scale * factor : 1, this.wrap.clientWidth / 2, this.wrap.clientHeight / 2);
  }

  wheel = (event: WheelEvent) => {
    event.preventDefault();
    const {left, top} = this.wrap.getBoundingClientRect();
    const delta = Math.max(-200, Math.min(200, event.deltaY));
    this.zoomAt(this.scale * Math.exp(-delta * 0.0015), event.clientX - left, event.clientY - top);
  };

  pointerDown = (event: PointerEvent) => {
    if (this.drag || event.button !== 0 || !event.isPrimary) return;
    if ((event.target as Element).closest('.node-card, .canvas-hud')) return;
    this.wrap.setPointerCapture(event.pointerId);
    this.drag = {id: event.pointerId, x: event.clientX, y: event.clientY, moved: false};
    this.wrap.classList.add('dragging');
  };

  pointerMove = (event: PointerEvent) => {
    const drag = this.drag;
    if (!drag || drag.id !== event.pointerId) return;
    const dx = event.clientX - drag.x;
    const dy = event.clientY - drag.y;
    if (!drag.moved && dx * dx + dy * dy < 25) return;
    drag.moved = true;
    drag.x = event.clientX;
    drag.y = event.clientY;
    this.followFit = false;
    this.x += dx;
    this.y += dy;
    this.schedule();
  };

  /** A background click deselects. A drag, even back to its origin, never does. */
  pointerUp(event: PointerEvent) {
    if (this.drag?.id !== event.pointerId) return false;
    this.pointerMove(event);
    const clicked = !this.drag.moved;
    this.endDrag();
    return clicked;
  }

  endDrag = (event?: PointerEvent) => {
    if (!this.drag || (event && this.drag.id !== event.pointerId)) return;
    this.drag = undefined;
    this.wrap.classList.remove('dragging');
  };
}
