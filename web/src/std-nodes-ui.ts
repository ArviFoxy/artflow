import './direction-dial';
import './scalar-control';
import './color-studio';
import type { Angles } from './direction';
import type { DirectionDial } from './direction-dial';
import type { ScalarControl, ScalarParams } from './scalar-control';
import type { ColorStudio } from './color-studio';
import { isHexColor } from './drafts';
import {
  cardHeaderHeight,
  registerNodeUi,
  registerValueUi,
  textBodyHeight,
  type NodeCardContext,
  type NodeEditorContext,
  type NodeInspectorContext,
} from './node-ui';

function asObj(value: unknown): Record<string, unknown> {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function stopEditorKeys(event: KeyboardEvent) {
  if (event.key === 'Enter' || event.key === 'Escape') {
    event.stopPropagation();
    if (event.key === 'Escape') (event.currentTarget as HTMLElement).blur();
  }
}

function stopScrollableWheel(event: WheelEvent) {
  const el = event.currentTarget as HTMLElement;
  if (!event.ctrlKey && el.scrollHeight > el.clientHeight) {
    event.stopPropagation();
  }
}

function readAngles(value: unknown, fallback: Record<string, unknown>): Angles {
  const src = asObj(value ?? fallback);
  const az = Number(src.azimuth ?? fallback.azimuth ?? 0);
  const el = Number(src.elevation ?? fallback.elevation ?? 0);
  return {
    azimuth: Number.isFinite(az) ? az : 0,
    elevation: Number.isFinite(el) ? el : 0,
  };
}

function readScalar(value: unknown, fallback: Record<string, unknown>): ScalarParams {
  const src = { ...fallback, ...asObj(value) };
  const num = (v: unknown) => {
    const n = Number(v);
    return v !== undefined && v !== null && Number.isFinite(n) ? n : undefined;
  };
  return {
    value: num(src.value) ?? 0,
    min: num(src.min),
    max: num(src.max),
    step: num(src.step),
    unit: typeof src.unit === 'string' ? src.unit : undefined,
  };
}

function applyStructured(
  ctx: Pick<NodeCardContext, 'pipelineId' | 'node' | 'draft' | 'drafts'>,
  next: unknown,
  error = ''
) {
  const { pipelineId, node, draft, drafts } = ctx;
  if (draft?.source) {
    drafts.setStructuredValue(pipelineId, node.id, next, error);
  } else {
    void drafts
      .ensureLoaded(pipelineId, node.id)
      .then(() => drafts.setStructuredValue(pipelineId, node.id, next, error));
  }
}

interface ColorSwatchHost extends HTMLDivElement {
  _input?: HTMLInputElement;
  _onHex?: (raw: string) => void;
}

function createInlineColorBar(
  label: string,
  initialHex: string,
  editable: boolean,
  onHex: (raw: string) => void
): ColorSwatchHost {
  const bar = document.createElement('div') as ColorSwatchHost;
  bar.className = editable ? 'swatch-bar editable' : 'swatch-bar';
  bar.style.background = isHexColor(initialHex) ? initialHex : '#303642';
  bar._onHex = onHex;
  if (editable) {
    const input = document.createElement('input');
    input.className = 'card-hex-input';
    input.type = 'text';
    input.maxLength = 7;
    input.spellcheck = false;
    input.setAttribute('aria-label', `${label} hex color`);
    input.value = initialHex;
    input.addEventListener('keydown', stopEditorKeys);
    input.addEventListener('input', () => bar._onHex?.(input.value));
    bar.appendChild(input);
    bar._input = input;
  } else {
    const span = document.createElement('span');
    span.textContent = initialHex;
    bar.appendChild(span);
  }
  return bar;
}

function updateInlineColorBar(
  el: HTMLElement,
  hexText: string,
  validHex: string,
  disabled: boolean,
  onHex: (raw: string) => void
) {
  const bar = el as ColorSwatchHost;
  bar._onHex = onHex;
  if (isHexColor(validHex)) bar.style.background = validHex;
  if (bar._input) {
    bar._input.disabled = disabled;
    if (document.activeElement !== bar._input && bar._input.value !== hexText) {
      bar._input.value = hexText;
    }
  } else if (bar.firstElementChild) {
    bar.firstElementChild.textContent = validHex;
  }
}

function formatByteSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function buildTextLinksInspector(ctx: NodeInspectorContext): HTMLElement {
  const wrap = document.createElement('div');
  const links = document.createElement('div');
  links.className = 'source-links';
  const seen = new Set<string>();
  for (const refs of Object.values(ctx.node.bindings)) {
    for (const ref of refs) {
      if (seen.has(ref.node)) continue;
      seen.add(ref.node);
      const target = ctx.pipe.nodes[ref.node];
      if (!target) continue;
      const btn = document.createElement('button');
      btn.textContent = `${target.title} \u2197`;
      btn.addEventListener('click', () => ctx.selectNode(ref.node));
      links.appendChild(btn);
    }
  }
  if (links.childElementCount > 0) wrap.appendChild(links);

  if (ctx.content?.kind === 'text' || ctx.content?.kind === 'error') {
    if (!ctx.content.text.trim()) {
      const empty = document.createElement('div');
      empty.className = 'empty-text';
      empty.textContent = 'Empty';
      wrap.appendChild(empty);
    } else {
      const pre = document.createElement('pre');
      pre.className = `node-content ${ctx.content.kind}`;
      pre.tabIndex = 0;
      pre.textContent = ctx.content.text;
      wrap.appendChild(pre);
    }
  }
  return wrap;
}

let registered = false;

/** Registers all standard library node & value UIs through the same public Node UI API
 *  that external node packs use. */
export function registerStandardNodeUis() {
  if (registered) return;
  registered = true;

  // 1. math.direction3@1 — draggable 3D orbital direction dial
  type DialHost = DirectionDial & { _ctx?: Pick<NodeCardContext, 'pipelineId' | 'node' | 'draft' | 'drafts'> };
  registerNodeUi('math.direction3@1', {
    inlineInspector: true,
    cardSize: ({ node }) => ({ w: 256, h: cardHeaderHeight(node) + 210 }),
    createCardBody: (ctx) => {
      const dial = document.createElement('direction-dial') as DialHost;
      dial.compact = true;
      dial.editable = !ctx.historical;
      dial.angles = readAngles(ctx.draft?.value, ctx.node.params);
      dial._ctx = ctx;
      if (!ctx.historical) void ctx.drafts.ensureLoaded(ctx.pipelineId, ctx.node.id);
      dial.addEventListener('direction-change', (ev) => {
        const cur = dial._ctx;
        if (!cur) return;
        applyStructured(cur, (ev as CustomEvent<Angles>).detail);
      });
      return dial;
    },
    updateCardBody: (el, ctx) => {
      const dial = el as DialHost;
      dial._ctx = ctx;
      dial.compact = true;
      dial.editable = !ctx.historical;
      dial.angles = readAngles(ctx.draft?.value, ctx.node.params);
    },
    createEditor: (ctx) => {
      const dial = document.createElement('direction-dial') as DialHost;
      dial.editable = true;
      dial.compact = ctx.mode === 'card';
      dial.angles = readAngles(ctx.draft.value, ctx.node.params);
      dial._ctx = ctx;
      dial.addEventListener('direction-change', (ev) => {
        const cur = dial._ctx;
        if (!cur) return;
        applyStructured(cur, (ev as CustomEvent<Angles>).detail);
      });
      return dial;
    },
    updateEditor: (el, ctx) => {
      const dial = el as DialHost;
      dial._ctx = ctx;
      dial.compact = ctx.mode === 'card';
      dial.angles = readAngles(ctx.draft.value, ctx.node.params);
    },
  });

  // 2. math.scalar@1 — numeric slider + number input
  type ScalarHost = ScalarControl & {
    _ctx?: Pick<NodeCardContext, 'pipelineId' | 'node' | 'draft' | 'drafts'>;
  };
  registerNodeUi('math.scalar@1', {
    inlineInspector: true,
    cardSize: ({ node }) => ({ w: 236, h: cardHeaderHeight(node) + 42 }),
    createCardBody: (ctx) => {
      const ctrl = document.createElement('scalar-control') as ScalarHost;
      ctrl.compact = true;
      ctrl.disabled = ctx.historical || !!ctx.draft?.saving;
      ctrl.params = readScalar(ctx.draft?.value, ctx.node.params);
      ctrl._ctx = ctx;
      if (!ctx.historical) void ctx.drafts.ensureLoaded(ctx.pipelineId, ctx.node.id);
      ctrl.addEventListener('scalar-change', (ev) => {
        const cur = ctrl._ctx;
        if (!cur) return;
        const nextVal = (ev as CustomEvent<ScalarParams>).detail.value;
        const base = asObj(cur.draft?.value ?? cur.node.params);
        applyStructured(cur, { ...base, value: nextVal });
      });
      return ctrl;
    },
    updateCardBody: (el, ctx) => {
      const ctrl = el as ScalarHost;
      ctrl._ctx = ctx;
      ctrl.compact = true;
      ctrl.disabled = ctx.historical || !!ctx.draft?.saving;
      ctrl.params = readScalar(ctx.draft?.value, ctx.node.params);
    },
    createEditor: (ctx) => {
      const ctrl = document.createElement('scalar-control') as ScalarHost;
      ctrl.compact = ctx.mode === 'card';
      ctrl.disabled = ctx.draft.saving;
      ctrl.params = readScalar(ctx.draft.value, ctx.node.params);
      ctrl._ctx = ctx;
      ctrl.addEventListener('scalar-change', (ev) => {
        const cur = ctrl._ctx;
        if (!cur) return;
        const nextVal = (ev as CustomEvent<ScalarParams>).detail.value;
        const base = asObj(cur.draft?.value ?? cur.node.params);
        applyStructured(cur, { ...base, value: nextVal });
      });
      return ctrl;
    },
    updateEditor: (el, ctx) => {
      const ctrl = el as ScalarHost;
      ctrl._ctx = ctx;
      ctrl.compact = ctx.mode === 'card';
      ctrl.disabled = ctx.draft.saving;
      ctrl.params = readScalar(ctx.draft.value, ctx.node.params);
    },
  });

  // 3. color.value@1 — inline hex swatch on card, Color Studio in inspector
  type ColorStudioHost = ColorStudio & { _ctx?: NodeEditorContext };
  const extractColorParam = (val: unknown, fallback: Record<string, unknown>): string => {
    const raw = asObj(val).color ?? fallback.color;
    return typeof raw === 'string' ? raw : '#ffffff';
  };
  registerNodeUi('color.value@1', {
    inlineInspector: true,
    wideInspector: true,
    cardSize: ({ node }) => ({ h: cardHeaderHeight(node) + 34 }),
    createCardBody: (ctx) => {
      if (!ctx.historical) void ctx.drafts.ensureLoaded(ctx.pipelineId, ctx.node.id);
      const hex = extractColorParam(ctx.draft?.value, ctx.node.params);
      const onHex = (raw: string) => {
        const clean = raw.trim().replace(/^#?/, '#').toLowerCase();
        const base = asObj(ctx.draft?.value ?? ctx.node.params);
        if (isHexColor(clean)) {
          applyStructured(ctx, { ...base, color: clean });
        } else {
          applyStructured(ctx, base, 'Enter a six-digit hex color');
        }
      };
      return createInlineColorBar(ctx.node.title, hex, !ctx.historical, onHex);
    },
    updateCardBody: (el, ctx) => {
      const hex = extractColorParam(ctx.draft?.value, ctx.node.params);
      updateInlineColorBar(el, hex, hex, ctx.historical || !!ctx.draft?.saving, (raw) => {
        const clean = raw.trim().replace(/^#?/, '#').toLowerCase();
        const base = asObj(ctx.draft?.value ?? ctx.node.params);
        if (isHexColor(clean)) {
          applyStructured(ctx, { ...base, color: clean });
        } else {
          applyStructured(ctx, base, 'Enter a six-digit hex color');
        }
      });
    },
    createEditor: (ctx) => {
      if (ctx.mode === 'card') {
        const hex = extractColorParam(ctx.draft.value, ctx.node.params);
        return createInlineColorBar(ctx.node.title, hex, true, (raw) => {
          const clean = raw.trim().replace(/^#?/, '#').toLowerCase();
          const base = asObj(ctx.draft.value);
          if (isHexColor(clean)) {
            applyStructured(ctx, { ...base, color: clean });
          } else {
            applyStructured(ctx, base, 'Enter a six-digit hex color');
          }
        });
      }
      const studio = document.createElement('color-studio') as ColorStudioHost;
      studio.initial = extractColorParam(ctx.draft.source?.value, ctx.node.params);
      studio.current = extractColorParam(ctx.draft.value, ctx.node.params);
      studio.swatches = ctx.swatches;
      studio._ctx = ctx;
      studio.addEventListener('picked', (ev) => {
        const cur = studio._ctx;
        if (!cur) return;
        const picked = (ev as CustomEvent<string | null>).detail;
        const base = asObj(cur.draft.value);
        if (picked) {
          applyStructured(cur, { ...base, color: picked });
        } else {
          applyStructured(cur, base, 'Enter a six-digit hex color');
        }
      });
      return studio;
    },
    updateEditor: (el, ctx) => {
      if (ctx.mode === 'card') {
        const hex = extractColorParam(ctx.draft.value, ctx.node.params);
        updateInlineColorBar(el, hex, hex, ctx.draft.saving, (raw) => {
          const clean = raw.trim().replace(/^#?/, '#').toLowerCase();
          const base = asObj(ctx.draft.value);
          if (isHexColor(clean)) {
            applyStructured(ctx, { ...base, color: clean });
          } else {
            applyStructured(ctx, base, 'Enter a six-digit hex color');
          }
        });
        return;
      }
      const studio = el as ColorStudioHost;
      studio._ctx = ctx;
      studio.initial = extractColorParam(ctx.draft.source?.value, ctx.node.params);
      studio.current = extractColorParam(ctx.draft.value, ctx.node.params);
      studio.swatches = ctx.swatches;
    },
  });

  // 4. text.value@1 — inline editable text parameter
  type TextAreaHost = HTMLTextAreaElement & {
    _ctx?: Pick<NodeCardContext, 'pipelineId' | 'node' | 'draft' | 'drafts'>;
  };
  const extractTextParam = (val: unknown, fallback: Record<string, unknown>): string => {
    const raw = asObj(val).text ?? fallback.text;
    return typeof raw === 'string' ? raw : '';
  };
  registerNodeUi('text.value@1', {
    inlineInspector: true,
    cardSize: ({ node, content }) => ({
      w: 300,
      h:
        cardHeaderHeight(node) +
        textBodyHeight(
          content?.kind === 'text' ? content.text : extractTextParam(undefined, node.params),
          true
        ),
    }),
    createCardBody: (ctx) => {
      if (ctx.historical) {
        const text = extractTextParam(undefined, ctx.node.params);
        if (!text.trim()) {
          const empty = document.createElement('div');
          empty.className = 'empty-text';
          empty.textContent = 'Empty';
          return empty;
        }
        const pre = document.createElement('pre');
        pre.className = 'node-content text';
        pre.textContent = text;
        pre.addEventListener('wheel', stopScrollableWheel);
        return pre;
      }
      void ctx.drafts.ensureLoaded(ctx.pipelineId, ctx.node.id);
      const area = document.createElement('textarea') as TextAreaHost;
      area.className = 'card-inline-text';
      area.placeholder = 'Empty';
      area.setAttribute('aria-label', ctx.node.title);
      area.value = extractTextParam(ctx.draft?.value, ctx.node.params);
      area._ctx = ctx;
      area.addEventListener('wheel', stopScrollableWheel);
      area.addEventListener('keydown', (e) => {
        if (e.key === 'Escape') {
          e.stopPropagation();
          area.blur();
        } else if (e.key === 'Enter') {
          e.stopPropagation();
        }
      });
      area.addEventListener('input', () => {
        const cur = area._ctx;
        if (!cur) return;
        const base = asObj(cur.draft?.value ?? cur.node.params);
        applyStructured(cur, { ...base, text: area.value });
      });
      return area;
    },
    updateCardBody: (el, ctx) => {
      if (ctx.historical) {
        const text = extractTextParam(undefined, ctx.node.params);
        el.textContent = text.trim() ? text : 'Empty';
        return;
      }
      const area = el as TextAreaHost;
      area._ctx = ctx;
      area.disabled = !!ctx.draft?.saving;
      const next = extractTextParam(ctx.draft?.value, ctx.node.params);
      if (document.activeElement !== area && area.value !== next) {
        area.value = next;
      }
    },
    createEditor: (ctx) => {
      const area = document.createElement('textarea') as TextAreaHost;
      area.className = ctx.mode === 'card' ? 'card-inline-text' : '';
      area.placeholder = 'Empty';
      area.setAttribute('aria-label', ctx.node.title);
      area.value = extractTextParam(ctx.draft.value, ctx.node.params);
      area._ctx = ctx;
      area.addEventListener('wheel', stopScrollableWheel);
      area.addEventListener('keydown', (e) => {
        if (e.key === 'Escape') {
          e.stopPropagation();
          area.blur();
        } else if (e.key === 'Enter') {
          e.stopPropagation();
        }
      });
      area.addEventListener('input', () => {
        const cur = area._ctx;
        if (!cur) return;
        const base = asObj(cur.draft?.value ?? cur.node.params);
        applyStructured(cur, { ...base, text: area.value });
      });
      return area;
    },
    updateEditor: (el, ctx) => {
      const area = el as TextAreaHost;
      area._ctx = ctx;
      area.disabled = ctx.draft.saving;
      const next = extractTextParam(ctx.draft.value, ctx.node.params);
      if (document.activeElement !== area && area.value !== next) {
        area.value = next;
      }
    },
  });

  // 5. Image sizing contributions (wide comparison sheets & compact resizes)
  registerNodeUi('image.grid@1', {
    cardSize: ({ hasImage }) => ({ w: 390, thumbH: hasImage ? 248 : 0 }),
  });
  registerNodeUi('image.diff@1', {
    cardSize: ({ hasImage }) => ({ w: 390, thumbH: hasImage ? 248 : 0 }),
  });
  registerNodeUi('image.resize@1', {
    cardSize: ({ hasImage }) => ({ thumbH: hasImage ? 104 : 0 }),
  });

  // 6. Computed text nodes: jump links to upstream sources in inspector
  registerNodeUi('text.concat@1', { createInspector: buildTextLinksInspector });
  registerNodeUi('text.format@1', { createInspector: buildTextLinksInspector });

  // 7. Value UI: color (used by bare-hex YAML loaders such as palette entries)
  registerValueUi('color', {
    wideInspector: true,
    createEditor: (ctx) => {
      if (ctx.mode === 'card') {
        const validHex = typeof ctx.draft.value === 'string' ? ctx.draft.value : '#ffffff';
        return createInlineColorBar(ctx.node.title, ctx.draft.draftText || validHex, true, (raw) =>
          ctx.drafts.setColor(ctx.pipelineId, ctx.node.id, raw)
        );
      }
      const studio = document.createElement('color-studio') as ColorStudioHost;
      studio.initial = typeof ctx.draft.source?.value === 'string' ? ctx.draft.source.value : '#ffffff';
      studio.current = typeof ctx.draft.value === 'string' ? ctx.draft.value : studio.initial;
      studio.swatches = ctx.swatches;
      studio._ctx = ctx;
      studio.addEventListener('picked', (ev) => {
        const cur = studio._ctx;
        if (!cur) return;
        cur.drafts.setColor(cur.pipelineId, cur.node.id, (ev as CustomEvent<string | null>).detail);
      });
      return studio;
    },
    updateEditor: (el, ctx) => {
      if (ctx.mode === 'card') {
        const validHex = typeof ctx.draft.value === 'string' ? ctx.draft.value : '#ffffff';
        updateInlineColorBar(el, ctx.draft.draftText || validHex, validHex, ctx.draft.saving, (raw) =>
          ctx.drafts.setColor(ctx.pipelineId, ctx.node.id, raw)
        );
        return;
      }
      const studio = el as ColorStudioHost;
      studio._ctx = ctx;
      studio.initial = typeof ctx.draft.source?.value === 'string' ? ctx.draft.source.value : '#ffffff';
      studio.current = typeof ctx.draft.value === 'string' ? ctx.draft.value : studio.initial;
      studio.swatches = ctx.swatches;
    },
  });

  // 8. Value UI: asset (safe sandboxed preview / download for opaque binary assets)
  registerValueUi('asset', {
    createPreview: (ctx) => {
      const outputs = ctx.record?.outputs ?? {};
      const meta = Object.values(outputs).find(
        (o) => (o.kind === 'asset' || o.kind === 'bytes') && o.blob_sha256
      );
      const wrap = document.createElement('div');
      wrap.className = 'asset-preview';
      const mediaType =
        meta?.media_type ??
        (ctx.content?.kind === 'asset' ? ctx.content.media_type : 'application/octet-stream');
      const bytes = meta?.bytes ?? (ctx.content?.kind === 'asset' ? ctx.content.bytes : 0);
      const ext = meta?.extension ?? (ctx.content?.kind === 'asset' ? ctx.content.extension : 'bin');

      const summary = document.createElement('div');
      summary.className = 'asset-meta';
      summary.textContent = `${mediaType} \u00b7 ${formatByteSize(bytes)}`;
      wrap.appendChild(summary);

      if (meta?.blob_sha256) {
        const url = `/api/v1/blobs/${encodeURIComponent(meta.blob_sha256)}?mime=${encodeURIComponent(mediaType)}`;
        if (mediaType.startsWith('audio/')) {
          const audio = document.createElement('audio');
          audio.controls = true;
          audio.src = url;
          wrap.appendChild(audio);
        } else if (mediaType.startsWith('image/')) {
          const img = document.createElement('img');
          img.className = 'asset-preview-img';
          img.src = url;
          img.alt = ctx.node.title;
          wrap.appendChild(img);
        }
        const link = document.createElement('a');
        link.className = 'asset-download';
        link.href = url;
        link.download = `${ctx.node.id}.${ext}`;
        link.textContent = `Download .${ext}`;
        wrap.appendChild(link);
      }
      return wrap;
    },
  });
}
