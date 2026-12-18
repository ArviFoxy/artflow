export type ExecutionClass = 'loader' | 'local' | 'provider';

export type NodeStatus =
  | 'cached'
  | 'succeeded'
  | 'pinned_replay'
  | 'prepared'
  | 'blocked'
  | 'failed'
  | 'running';

export interface SocketSpec {
  name: string;
  value_type: unknown;
  optional: boolean;
}

export interface SocketRef {
  node: string;
  socket: string;
}

export interface ResolvedEdge {
  from_node: string;
  from_socket: string;
  to_node: string;
  to_socket: string;
  list_index: number | null;
  value_type: unknown;
}

export interface GroupSpec {
  title: string;
  color?: string;
  order: number;
}

export interface ResolvedNode {
  id: string;
  title: string;
  uses: string;
  category: string;
  execution_class: ExecutionClass;
  inputs: SocketSpec[];
  outputs: SocketSpec[];
  bindings: Record<string, SocketRef[]>;
  params: Record<string, unknown>;
  display_file?: string;
  display_files?: string[];
  group?: string;
  hidden?: boolean;
  preview_only?: boolean;
  ui?: string;
  secret_name?: string;
  live_preview?: boolean;
}

export interface ResolvedPipeline {
  id: string;
  path: string;
  groups?: Record<string, GroupSpec>;
  nodes: Record<string, ResolvedNode>;
  edges: ResolvedEdge[];
  topo_order: string[];
  targets: Record<string, SocketRef>;
}

export interface Diagnostic {
  severity: string;
  code: string;
  message: string;
}

export interface StoredOutputMeta {
  kind: string;
  png_sha256?: string;
  json_sha256?: string;
  blob_sha256?: string;
  bytes?: number;
  media_type?: string;
  extension?: string;
  width?: number;
  height?: number;
  value?: number;
}

export interface NodeRunRecord {
  node_id: string;
  uses: string;
  status: NodeStatus;
  work_key: string;
  request_digest: string | null;
  change_reasons: string[];
  elapsed_ms: number;
  outputs: Record<string, StoredOutputMeta>;
  preview_png_sha256: string | null;
  metrics: Record<string, unknown>;
  diagnostics: Diagnostic[];
  error: string | null;
}

export interface DirtyFileDiff {
  path: string;
  status: string;
  diff_excerpt: string;
}

export interface GitProvenance {
  worktree: string;
  branch: string;
  commit: string;
  dirty: boolean;
  node_code_changed: boolean;
  dirty_files: DirtyFileDiff[];
}

export interface RunRecord {
  run_id: string;
  project_id: string;
  pipeline_id: string;
  target: string;
  started_at: string;
  finished_at: string;
  status: string;
  provenance: GitProvenance;
  graph: ResolvedPipeline;
  nodes: Record<string, NodeRunRecord>;
  materialized_outputs: Record<string, string>;
}

export interface ProviderUsage {
  input_text_tokens?: number;
  input_image_tokens?: number;
  cached_input_tokens?: number;
  output_text_tokens?: number;
  output_image_tokens?: number;
  thoughts_tokens?: number;
  total_tokens?: number;
}

export interface CostEstimate {
  estimated_usd: number;
  rate_as_of: string;
  matched_model: string;
  input_text_usd: number;
  input_image_usd: number;
  output_text_usd: number;
  output_image_usd: number;
}

export interface SpendSummary {
  last_1h_usd: number;
  last_1h_calls: number;
  last_24h_usd: number;
  last_24h_calls: number;
  total_usd: number;
  total_calls: number;
  unknown_cost_calls: number;
  maybe_billed_calls: number;
  rate_as_of: string;
}

export interface PrepRecord {
  prep_id: string;
  confirm_code: string;
  project_id: string;
  pipeline_id: string;
  target: string;
  node_id: string;
  created_at: string;
  model: string;
  request_digest: string;
  prompt_sha256: string;
  prompt_preview: string;
  input_image_sha256s: string[];
  matching_attempts: string[];
  price_note: string;
  estimated_cost?: CostEstimate | null;
  run_id: string;
}

export interface AttemptRecord {
  attempt_id: string;
  prep_id: string;
  preparation_run_id?: string | null;
  pipeline_id: string;
  target: string;
  node_id: string;
  run_id: string;
  dispatched_at: string;
  finalized_at: string | null;
  outcome: 'dispatched' | 'succeeded' | 'rejected' | 'failed' | 'unknown';
  provider: string;
  model: string;
  returned_model?: string | null;
  provenance?: GitProvenance;
  request_digest: string;
  input_image_sha256s: string[];
  output_png_sha256: string | null;
  usage?: ProviderUsage | null;
  cost_estimate?: CostEstimate | null;
  preflight_cost_estimate?: CostEstimate | null;
  error: string | null;
}

export interface PinnedEntry {
  node: string;
  request_digest: string;
  attempt_id: string;
  artifact_sha256: string;
  original_file: string;
  model: string;
}

export type ContentPreview =
  | { kind: 'color'; hex: string }
  | { kind: 'scalar'; value: number }
  | { kind: 'asset'; media_type: string; extension: string; bytes: number }
  | { kind: 'yaml' | 'text' | 'error'; text: string };

export interface ColorSwatch {
  id: string;
  label: string;
  hex: string;
}

export type PreviewBackground = 'checker' | 'dark' | 'light' | { node: string };

export interface ProjectPayload {
  available_secrets: string[];
  paid_enabled: boolean;
  source_keys: Record<string, Record<string, string>>;
  node_previews: Record<string, Record<string, ContentPreview>>;
  node_cost_estimates?: Record<string, Record<string, CostEstimate>>;
  project_id: string;
  default_target: string | null;
  owned_dirs: string[];
  provenance: GitProvenance;
  pipelines: Record<string, ResolvedPipeline>;
  lockfiles: Record<string, { format: number; pipeline_id: string; pins: Record<string, PinnedEntry> }>;
}

export interface StoreEvent {
  seq: number;
  timestamp: string;
  kind: string;
  pipeline_id: string;
  run_id: string | null;
  node_id: string | null;
  payload: Record<string, unknown>;
}
