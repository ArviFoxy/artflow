interface Drag {
  id: number;
  x: number;
  y: number;
  moved: boolean;
  touch: boolean;
  onCard: boolean;
  captured: boolean;
}

interface TouchPoint {
  x: number;
  y: number;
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
  private touches = new Map<number, TouchPoint>();
  private pinched = false;
  private suppressClickUntil = 0;

  connect(wrap: HTMLElement) {
    this.wrap = wrap;
    this.stage = wrap.querySelector('.canvas-stage')!;
    this.level = wrap.querySelector('.zoom-level')!;
    this.wrap.addEventListener?.('click', this.blockDraggedClick, true);
    this.resize = new ResizeObserver(() => {
      if (this.followFit) this.fit();
    });
    this.resize.observe(wrap);
    this.schedule();
  }

  disconnect() {
    this.wrap?.removeEventListener?.('click', this.blockDraggedClick, true);
    this.resize?.disconnect();
    this.touches.clear();
    this.pinched = false;
    this.endDrag();
    if (this.frame !== null) cancelAnimationFrame(this.frame);
    this.frame = null;
  }

  private blockDraggedClick = (event: MouseEvent) => {
    if (Date.now() <= this.suppressClickUntil) {
      this.suppressClickUntil = 0;
      event.stopPropagation();
      event.preventDefault();
    }
  };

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

  private capture(pointerId: number) {
    try {
      this.wrap.setPointerCapture(pointerId);
    } catch {
      // Synthetic pointer events in unit tests or already-released touches may reject capture.
    }
  }

  pointerDown = (event: PointerEvent) => {
    const isTouch = event.pointerType === 'touch';
    const target = event.target as Element | null;
    if (isTouch) {
      if (target?.closest?.('.canvas-hud, direction-dial, input, select, button, .card-dirty-bar')) {
        return;
      }
      const scrollable = target?.closest?.('textarea, .node-content') as HTMLElement | null;
      if (
        this.touches.size === 0 &&
        scrollable &&
        scrollable.scrollHeight > scrollable.clientHeight + 2
      ) {
        return;
      }
      this.touches.set(event.pointerId, {x: event.clientX, y: event.clientY});
      if (this.touches.size >= 2) {
        this.pinched = true;
        this.drag = undefined;
        this.wrap.classList.remove('dragging');
        for (const id of this.touches.keys()) this.capture(id);
        return;
      }
      const onCard = !!target?.closest?.('.node-card');
      if (!onCard) {
        this.capture(event.pointerId);
        this.wrap.classList.add('dragging');
      }
      this.drag = {
        id: event.pointerId,
        x: event.clientX,
        y: event.clientY,
        moved: false,
        touch: true,
        onCard,
        captured: !onCard,
      };
      return;
    }

    if (this.drag || event.button !== 0 || !event.isPrimary) return;
    if (target?.closest?.('.node-card, .canvas-hud')) return;
    this.capture(event.pointerId);
    this.drag = {
      id: event.pointerId,
      x: event.clientX,
      y: event.clientY,
      moved: false,
      touch: false,
      onCard: false,
      captured: true,
    };
    this.wrap.classList.add('dragging');
  };

  pointerMove = (event: PointerEvent) => {
    if (this.touches.has(event.pointerId)) {
      if (this.touches.size >= 2) {
        const ids = [...this.touches.keys()].slice(0, 2);
        const a0 = this.touches.get(ids[0])!;
        const b0 = this.touches.get(ids[1])!;
        const mx0 = (a0.x + b0.x) / 2;
        const my0 = (a0.y + b0.y) / 2;
        const d0 = Math.hypot(b0.x - a0.x, b0.y - a0.y);

        this.touches.set(event.pointerId, {x: event.clientX, y: event.clientY});

        const a1 = this.touches.get(ids[0])!;
        const b1 = this.touches.get(ids[1])!;
        const mx1 = (a1.x + b1.x) / 2;
        const my1 = (a1.y + b1.y) / 2;
        const d1 = Math.hypot(b1.x - a1.x, b1.y - a1.y);

        this.followFit = false;
        this.x += mx1 - mx0;
        this.y += my1 - my0;
        if (d0 > 1 && d1 > 1) {
          const {left, top} = this.wrap.getBoundingClientRect();
          this.zoomAt(this.scale * (d1 / d0), mx1 - left, my1 - top);
        } else {
          this.schedule();
        }
        return;
      }
      this.touches.set(event.pointerId, {x: event.clientX, y: event.clientY});
    }

    const drag = this.drag;
    if (!drag || drag.id !== event.pointerId) return;
    const dx = event.clientX - drag.x;
    const dy = event.clientY - drag.y;
    if (dx === 0 && dy === 0) return;
    const threshold = drag.touch && drag.onCard ? 64 : 25;
    if (!drag.moved && dx * dx + dy * dy < threshold) return;
    if (!drag.moved) {
      drag.moved = true;
      if (!drag.captured) {
        this.capture(event.pointerId);
        drag.captured = true;
        this.wrap.classList.add('dragging');
      }
    }
    drag.x = event.clientX;
    drag.y = event.clientY;
    this.followFit = false;
    this.x += dx;
    this.y += dy;
    this.schedule();
  };

  /** A background click deselects. A drag, even back to its origin, never does. */
  pointerUp(event: PointerEvent) {
    if (this.touches.has(event.pointerId)) {
      this.touches.delete(event.pointerId);
      if (this.pinched) {
        this.suppressClickUntil = Date.now() + 400;
        if (this.touches.size === 0) this.pinched = false;
        return false;
      }
    }
    if (this.drag?.id !== event.pointerId) return false;
    this.pointerMove(event);
    const moved = this.drag.moved;
    const onCard = this.drag.onCard;
    if (moved && onCard) {
      this.suppressClickUntil = Date.now() + 400;
    }
    this.endDrag();
    return !moved && !onCard;
  }

  endDrag = (event?: PointerEvent) => {
    if (event && this.touches.has(event.pointerId)) {
      this.touches.delete(event.pointerId);
      if (this.touches.size === 0) this.pinched = false;
    }
    if (!this.drag || (event && this.drag.id !== event.pointerId)) return;
    this.drag = undefined;
    this.wrap.classList.remove('dragging');
  };
}
