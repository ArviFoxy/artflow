import type { NodeSize } from './layout';
import type {
  AttemptRecord,
  ColorSwatch,
  ContentPreview,
  NodeRunRecord,
  NodeStatus,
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

/** Optional sockets only make a value computed when they are connected. */
export function nodeKind(node: ResolvedNode) {
  if (node.execution_class !== 'local') return node.execution_class;
  return node.inputs.some(input => !input.optional) || Object.values(node.bindings).some(refs => refs.length)
    ? 'transform' : 'inline';
}

export function fileKind(node: ResolvedNode) {
  const type = node.outputs[0]?.value_type;
  if (type === 'image') return 'Image';
  if (type === 'params') return 'YAML';
  if (type === 'text') return 'Text';
  return 'Asset';
}

export function fileLabel(node: ResolvedNode) {
  const path = node.display_file ?? String(node.params.file ?? '');
  const extension = path.match(/\.([a-z0-9]{1,5})$/i)?.[1];
  return extension && !/^ya?ml$/i.test(extension) ? extension.toUpperCase() : fileKind(node);
}

export function nodeProvider(node: ResolvedNode) {
  return node.uses.split(/[.@]/, 1)[0];
}

export function providerBrand(provider: string) {
  if (provider === 'google') return { logo: '/providers/gemini.svg', name: 'Google Gemini' };
  if (provider === 'openai') return { logo: '/providers/chatgpt.svg', name: 'OpenAI ChatGPT' };
}

export function modelLabel(provider: string, model: unknown) {
  if (!model) return provider;
  return providerBrand(provider) ? String(model) : `${provider} / ${model}`;
}

export type CardStatus = NodeStatus | 'idle' | 'unknown' | 'dispatched';

/** A provider can lose the response after dispatch. The run alone reports this as failed. */
export function cardStatus(record?: NodeRunRecord, attempt?: AttemptRecord): CardStatus {
  const outcome = attempt?.outcome;
  if (outcome === 'unknown' || outcome === 'dispatched') return outcome;
  return record?.status ?? 'idle';
}

export const modelRowHeight = 32;

const textMetrics = typeof document === 'undefined' ? null : document.createElement('canvas').getContext('2d');

/** The frame owns the title, status and model, even for custom card bodies. */
function frameWidth(node: ResolvedNode) {
  if (!textMetrics) return 0;
  const family = '"Segoe UI Variable Text","Segoe UI",system-ui,sans-serif';
  const kind = nodeKind(node);
  const label = kind === 'loader' ? fileLabel(node).toUpperCase() : kind === 'provider' ? 'AI' : '';
  textMetrics.font = '650 11px ' + family;
  const badge = label ? 16 + Math.ceil(textMetrics.measureText(label).width + label.length * .66) : 0;
  // Size for the larger overview title. Status and selection never affect the frame.
  textMetrics.font = '620 18px ' + family;
  const header = 22 + 28 + badge + Math.ceil(textMetrics.measureText(node.title).width);
  if (node.execution_class !== 'provider') return header;
  textMetrics.font = '13px Consolas,monospace';
  const model = modelLabel(nodeProvider(node), node.params.model);
  return Math.max(header, 34 + Math.ceil(textMetrics.measureText(model).width));
}

/** Height of the card header + socket rows shared by ELK and the DOM. */
export function cardHeaderHeight(node: ResolvedNode): number {
  const rows = Math.max(node.inputs.length, node.outputs.length, 1);
  return 38 + rows * 19;
}

/** Reserved body height for text previews and inline text editors inside a 300px card. */
export function textBodyHeight(text: string, editable: boolean): number {
  const trimmed = text.trim();
  if (!trimmed) return editable ? 68 : 36;
  const source = editable ? text.replace(/\r\n/g, '\n') : trimmed;
  let lines = 0;
  for (const line of source.split('\n')) {
    lines += Math.max(1, Math.ceil(line.length / 32));
  }
  const minLines = editable ? 2 : 1;
  const clamped = Math.min(Math.max(lines, minLines), 7);
  return clamped * 21 + (editable ? 22 : 12);
}

/** Reserved body height for YAML previews and inline YAML editors. */
export function yamlBodyHeight(text: string): number {
  const raw = text.trimEnd();
  if (!raw) return 2 * 18 + 26;
  let lines = 0;
  for (const line of raw.split('\n')) {
    lines += Math.max(1, Math.ceil(line.length / 22));
  }
  const clamped = Math.max(1, Math.min(lines, 10));
  return clamped * 18 + 26;
}

/** Reserve the same space for each card part in ELK and in the DOM. */
export function nodeSize(
  node: ResolvedNode,
  content: ContentPreview | undefined,
  hasImage: boolean
): NodeSize {
  const isImageLoader =
    node.execution_class === 'loader' &&
    node.outputs.some((o) => o.value_type === 'image');
  const isTextLoader =
    node.execution_class === 'loader' &&
    node.outputs.some((o) => o.value_type === 'text');
  const isYamlLoader =
    node.execution_class === 'loader' &&
    node.outputs.some((o) => o.value_type === 'params');
  const isText = content?.kind === 'text' || content?.kind === 'error' || isTextLoader;
  const editableText =
    node.execution_class === 'loader' && node.outputs[0]?.value_type === 'text';
  const defaultW = isText ? 300 : node.execution_class === 'provider' ? 240 : isYamlLoader ? 236 : 220;
  const defaultThumbH = !hasImage ? 0 : isImageLoader ? 106 : 150;
  let defaultH = cardHeaderHeight(node);
  if (hasImage) defaultH += defaultThumbH + 8;
  if (content?.kind === 'color') defaultH += 34;
  if (content?.kind === 'scalar') defaultH += 42;
  if (content?.kind === 'asset') defaultH += 38;
  if (isText) {
    const raw = content?.kind === 'text' || content?.kind === 'error' ? content.text : '';
    defaultH += textBodyHeight(raw, editableText);
  }
  if (content?.kind === 'yaml') {
    defaultH += yamlBodyHeight(content.text);
  } else if (isYamlLoader && !content) {
    defaultH += yamlBodyHeight('');
  }
  if (node.execution_class === 'provider') defaultH += modelRowHeight;

  const defaultSize: NodeSize = { w: defaultW, h: defaultH, thumbH: defaultThumbH };
  const override = getNodeUi(node)?.cardSize?.({ node, content, hasImage, defaultSize });
  const w = Math.max(override?.w ?? defaultSize.w, frameWidth(node));
  const thumbH = override?.thumbH ?? defaultSize.thumbH;
  const h = override?.h ?? defaultSize.h + (hasImage ? thumbH - defaultSize.thumbH : 0);
  return { w, h, thumbH };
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
