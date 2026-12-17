import type { NodeSize } from './layout';
import type {
  ColorSwatch,
  ContentPreview,
  NodeRunRecord,
  PreviewBackground,
  ResolvedNode,
  ResolvedPipeline,
} from './types';
import type { NodeDraftState, NodeDraftStore } from './drafts';

export interface NodeSizeContext {
  node: ResolvedNode;
  content?: ContentPreview;
  hasImage: boolean;
  defaultSize: NodeSize;
}

export interface NodeCardContext {
  pipelineId: string;
  node: ResolvedNode;
  content?: ContentPreview;
  imageUrl?: string;
  draft?: NodeDraftState;
  drafts: NodeDraftStore;
  swatches: ColorSwatch[];
  historical: boolean;
}

export interface NodeEditorContext {
  pipelineId: string;
  node: ResolvedNode;
  draft: NodeDraftState;
  drafts: NodeDraftStore;
  swatches: ColorSwatch[];
  mode: 'card' | 'inspector';
}

export interface NodeInspectorContext {
  pipelineId: string;
  pipe: ResolvedPipeline;
  node: ResolvedNode;
  record?: NodeRunRecord;
  content?: ContentPreview;
  imageUrl?: string | null;
  selectNode: (nodeId: string) => void;
}

export interface NodeUiContribution {
  cardSize?: (ctx: NodeSizeContext) => Partial<NodeSize> | void;
  createCardBody?: (ctx: NodeCardContext) => HTMLElement | null;
  updateCardBody?: (el: HTMLElement, ctx: NodeCardContext) => void;
  createEditor?: (ctx: NodeEditorContext) => HTMLElement | null;
  updateEditor?: (el: HTMLElement, ctx: NodeEditorContext) => void;
  createInspector?: (ctx: NodeInspectorContext) => HTMLElement | null;
  inlineInspector?: boolean;
  wideInspector?: boolean;
}

export interface ValuePreviewContext {
  pipelineId: string;
  node: ResolvedNode;
  record?: NodeRunRecord;
  content?: ContentPreview;
}

export interface ValueDiffContext {
  heading: string;
  previous: ContentPreview | null;
  current: ContentPreview | null;
  beforeUrl?: string;
  afterUrl?: string;
  bgClass: string;
  bgStyle: string;
  stale: boolean;
}

export interface ValueUiContribution {
  createPreview?: (ctx: ValuePreviewContext) => HTMLElement | null;
  createEditor?: (ctx: NodeEditorContext) => HTMLElement | null;
  updateEditor?: (el: HTMLElement, ctx: NodeEditorContext) => void;
  createDiff?: (ctx: ValueDiffContext) => HTMLElement | null;
  wideInspector?: boolean;
}

export interface ArtflowNodeUiApi {
  LitElement: unknown;
  html: unknown;
  svg: unknown;
  css: unknown;
  nothing: unknown;
  themeSheet: CSSStyleSheet | null;
  registerNodeUi: (nodeTypeOrKey: string, contribution: NodeUiContribution) => void;
  registerValueUi: (valueOrMediaType: string, contribution: ValueUiContribution) => void;
}

const nodeUis = new Map<string, NodeUiContribution>();
const valueUis = new Map<string, ValueUiContribution>();

export function registerNodeUi(nodeTypeOrKey: string, contribution: NodeUiContribution) {
  nodeUis.set(nodeTypeOrKey, contribution);
}

export function registerValueUi(valueOrMediaType: string, contribution: ValueUiContribution) {
  valueUis.set(valueOrMediaType, contribution);
}

export function getNodeUi(node: ResolvedNode): NodeUiContribution | undefined {
  if (node.ui && nodeUis.has(node.ui)) return nodeUis.get(node.ui);
  return nodeUis.get(node.uses);
}

export function getValueUi(key: string): ValueUiContribution | undefined {
  if (valueUis.has(key)) return valueUis.get(key);
  const slash = key.indexOf('/');
  if (slash > 0) return valueUis.get(key.slice(0, slash) + '/*');
  return undefined;
}

export function clearNodeUiRegistry() {
  nodeUis.clear();
  valueUis.clear();
}

function draftHexOverride(draft?: NodeDraftState): string | null {
  if (!draft?.dirty) return null;
  if (typeof draft.value === 'string' && /^#[0-9a-f]{6}$/i.test(draft.value)) {
    return draft.value;
  }
  if (draft.value && typeof draft.value === 'object' && 'color' in draft.value) {
    const c = (draft.value as { color?: unknown }).color;
    if (typeof c === 'string' && /^#[0-9a-f]{6}$/i.test(c)) return c;
  }
  return null;
}

/** Collects every color-valued node in the active pipeline from live previews (including unsaved drafts). */
export function pipelineColors(
  pipe: ResolvedPipeline | null,
  previews: Record<string, ContentPreview> | undefined,
  drafts?: NodeDraftStore
): ColorSwatch[] {
  if (!pipe || !previews) return [];
  const out: ColorSwatch[] = [];
  for (const id of pipe.topo_order) {
    const preview = previews[id];
    if (preview?.kind === 'color') {
      const hex = draftHexOverride(drafts?.get(pipe.id, id)) ?? preview.hex;
      out.push({ id, label: pipe.nodes[id]?.title ?? id, hex });
    }
  }
  return out;
}

/** Resolves the selected preview background to CSS class & inline style, following live edits. */
export function resolvePreviewBg(
  bg: PreviewBackground,
  swatches: ColorSwatch[]
): { cls: string; style: string } {
  if (typeof bg === 'string') {
    return { cls: `bg-${bg}`, style: '' };
  }
  const match = swatches.find((s) => s.id === bg.node);
  if (!match) return { cls: 'bg-checker', style: '' };
  return { cls: '', style: `background:${match.hex}` };
}

interface UiManifestBundle {
  id: string;
  entry_url: string;
  css_url: string | null;
}

const loadedBundles = new Set<string>();

/** Loads external node pack UI bundles registered on the Rust server before initial layout. */
export async function loadExternalNodeUiBundles(api: ArtflowNodeUiApi): Promise<string[]> {
  const errors: string[] = [];
  let bundles: UiManifestBundle[] = [];
  try {
    const res = await fetch('/api/v1/nodes/ui', { cache: 'no-store' });
    if (!res.ok) return [];
    const data = await res.json();
    bundles = Array.isArray(data.bundles) ? data.bundles : [];
  } catch {
    return [];
  }

  for (const b of bundles) {
    if (loadedBundles.has(b.entry_url)) continue;
    loadedBundles.add(b.entry_url);
    try {
      if (b.css_url && typeof document !== 'undefined') {
        const existing = document.head.querySelector(`link[data-artflow-ui="${b.id}"]`);
        if (!existing) {
          const link = document.createElement('link');
          link.rel = 'stylesheet';
          link.href = b.css_url;
          link.dataset.artflowUi = b.id;
          document.head.appendChild(link);
        }
      }
      const mod = await import(/* @vite-ignore */ b.entry_url);
      if (typeof mod.register === 'function') {
        await mod.register(api);
      } else if (typeof mod.default === 'function') {
        await mod.default(api);
      }
    } catch (err) {
      errors.push(`Node UI bundle "${b.id}" failed to load: ${String(err)}`);
    }
  }
  return errors;
}
