interface Bounds { x: number; y: number; w: number; h: number }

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
  private suppressedPointers = new Set<number>();
  private selection?: Bounds;
  private spaceDown = false;
  private spaceDragged = false;

  connect(wrap: HTMLElement) {
    this.wrap = wrap;
    this.stage = wrap.querySelector('.canvas-stage')!;
    this.level = wrap.querySelector('.zoom-level')!;
    this.wrap.addEventListener?.('click', this.blockDraggedClick, true);
    this.wrap.addEventListener?.('pointerdown', this.pointerDown, true);
    this.resize = new ResizeObserver(() => {
      if (this.selection) this.reveal(this.selection);
      else if (this.followFit) this.fit();
    });
    this.resize.observe(wrap);
    this.schedule();
  }

  disconnect() {
    this.wrap?.removeEventListener?.('click', this.blockDraggedClick, true);
    this.wrap?.removeEventListener?.('pointerdown', this.pointerDown, true);
    this.resize?.disconnect();
    this.touches.clear();
    this.pinched = false;
    this.endDrag();
    if (this.frame !== null) cancelAnimationFrame(this.frame);
    this.frame = null;
  }

  private blockDraggedClick = (event: MouseEvent) => {
    if ((event.target as Element).closest('.canvas-hud')) return;
    const id = (event as PointerEvent).pointerId;
    if (this.suppressedPointers.delete(id) || (event.detail === 0 && this.spaceDragged)) {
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
    this.wrap.classList.toggle?.('overview', this.scale < 0.45);
    const label = Math.round(this.scale * 100) + '%';
    if (this.level.textContent !== label) this.level.textContent = label;
  };

  setGraph({width, height}: {width: number; height: number}, reset: boolean) {
    this.graph = {width, height};
    if (reset) this.fit();
    else if (this.selection) this.reveal(this.selection);
    else if (this.followFit) this.fit();
  }

  fit = () => {
    if (!this.graph) return;
    const {clientWidth: w, clientHeight: h} = this.wrap;
    this.followFit = true;
    if (!w || !h) return;
    const {width, height} = this.graph;
    this.scale = Math.min(1, Math.max(1, w - 48) / width, Math.max(1, h - 48) / height);
    this.x = Math.round((w - width * this.scale) / 2);
    this.y = Math.round((h - height * this.scale) / 2);
    this.schedule();
  };

  select(bounds?: Bounds) {
    this.selection = bounds;
    if (bounds) this.reveal(bounds);
  }

  reveal({x, y, w, h}: Bounds) {
    const {clientWidth: width, clientHeight: height} = this.wrap;
    if (!width || !height) return;
    const adjust = (start: number, size: number, limit: number) =>
      Math.max(16 - start, Math.min(0, limit - 16 - start - size * this.scale));
    this.x += adjust(x * this.scale + this.x, w, width);
    this.y += adjust(y * this.scale + this.y, h, height - 54);
    this.schedule();
  }

  focusSelected = () => {
    if (!this.selection) return;
    const {x, y, w, h} = this.selection;
    const {clientWidth: width, clientHeight: height} = this.wrap;
    this.followFit = false;
    this.scale = Math.min(1, (width - 40) / w, (height - 90) / h);
    this.x = width / 2 - (x + w / 2) * this.scale;
    this.y = (height - 54) / 2 - (y + h / 2) * this.scale;
    this.schedule();
  };

  panKey(down: boolean) {
    this.spaceDown = down;
    if (down) this.spaceDragged = false;
    else setTimeout(() => (this.spaceDragged = false), 0);
    return this.spaceDragged;
  }

  private zoomAt(scale: number, x: number, y: number) {
    const next = Math.max(Math.min(0.18, this.scale), Math.min(2.5, scale));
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
    this.suppressedPointers.clear();
    if (target?.closest?.('.canvas-hud')) return;
    if (isTouch) {
      if (target?.closest?.('direction-dial[editable], input, select, button:not(.node-activate)')) {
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

    const pan = event.button === 1 || (event.button === 0 && this.spaceDown);
    if (this.drag || (!pan && event.button !== 0) || !event.isPrimary) return;
    if (!pan && target?.closest?.('.node-card')) return;
    if (pan) {
      event.preventDefault();
      event.stopPropagation();
    }
    this.capture(event.pointerId);
    this.drag = {
      id: event.pointerId,
      x: event.clientX,
      y: event.clientY,
      moved: false,
      touch: false,
      onCard: pan,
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
      if (this.spaceDown) this.spaceDragged = true;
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
        this.suppressedPointers.add(event.pointerId);
        if (this.touches.size === 0) this.pinched = false;
        return false;
      }
    }
    if (this.drag?.id !== event.pointerId) return false;
    this.pointerMove(event);
    const moved = this.drag.moved;
    const onCard = this.drag.onCard;
    if (moved && onCard) {
      this.suppressedPointers.add(event.pointerId);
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
