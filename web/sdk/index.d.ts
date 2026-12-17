import type { LitElement, html, svg, css, nothing } from 'lit';

export interface NodeSize {
  w: number;
  h: number;
  thumbH: number;
}

export interface ColorSwatch {
  id: string;
  label: string;
  hex: string;
}

export interface SocketSpec {
  name: string;
  value_type: unknown;
  optional: boolean;
}

export interface ResolvedNode {
  id: string;
  title: string;
  uses: string;
  category: string;
  execution_class: 'loader' | 'local' | 'provider';
  inputs: SocketSpec[];
  outputs: SocketSpec[];
  params: Record<string, unknown>;
  display_file?: string;
  group?: string;
  hidden?: boolean;
  ui?: string;
  secret_name?: string;
  live_preview?: boolean;
}

export type ContentPreview =
  | { kind: 'color'; hex: string }
  | { kind: 'scalar'; value: number }
  | { kind: 'asset'; media_type: string; extension: string; bytes: number }
  | { kind: 'yaml' | 'text' | 'error'; text: string };

export interface NodeDraftState {
  key: string;
  pipelineId: string;
  nodeId: string;
  loaded: boolean;
  saving: boolean;
  value: unknown;
  draftText: string;
  error: string;
  message: string;
  dirty: boolean;
}

export interface NodeDraftStore {
  setText(pipelineId: string, nodeId: string, nextText: string): void;
  setColor(pipelineId: string, nodeId: string, rawHex: string | null): void;
  setStructuredValue(pipelineId: string, nodeId: string, nextValue: unknown, error?: string): void;
  setYamlText(pipelineId: string, nodeId: string, rawYaml: string): void;
  discard(pipelineId: string, nodeId: string): void;
  save(pipelineId: string, nodeId: string): Promise<boolean>;
}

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

export interface NodeUiContribution {
  cardSize?: (ctx: NodeSizeContext) => Partial<NodeSize> | void;
  createCardBody?: (ctx: NodeCardContext) => HTMLElement | null;
  updateCardBody?: (el: HTMLElement, ctx: NodeCardContext) => void;
  createEditor?: (ctx: NodeEditorContext) => HTMLElement | null;
  updateEditor?: (el: HTMLElement, ctx: NodeEditorContext) => void;
  createInspector?: (ctx: Record<string, unknown>) => HTMLElement | null;
  inlineInspector?: boolean;
  wideInspector?: boolean;
}

export interface ValueUiContribution {
  createPreview?: (ctx: Record<string, unknown>) => HTMLElement | null;
  createEditor?: (ctx: NodeEditorContext) => HTMLElement | null;
  updateEditor?: (el: HTMLElement, ctx: NodeEditorContext) => void;
  createDiff?: (ctx: Record<string, unknown>) => HTMLElement | null;
  wideInspector?: boolean;
}

export interface ArtflowNodeUiApi {
  LitElement: typeof LitElement;
  html: typeof html;
  svg: typeof svg;
  css: typeof css;
  nothing: typeof nothing;
  themeSheet: CSSStyleSheet | null;
  registerNodeUi(nodeTypeOrKey: string, contribution: NodeUiContribution): void;
  registerValueUi(valueOrMediaType: string, contribution: ValueUiContribution): void;
}

export type RegisterNodeUiFn = (api: ArtflowNodeUiApi) => void | Promise<void>;
