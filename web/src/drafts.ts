import { parseDocument, stringify } from 'yaml';
import type { ResolvedNode } from './types';

export interface SourcePayload {
  file: string;
  revision: string;
  text: boolean;
  value: unknown;
}

export interface NodeDraftState {
  key: string;
  pipelineId: string;
  nodeId: string;
  endpoint: string;
  loading: boolean;
  loaded: boolean;
  saving: boolean;
  source?: SourcePayload;
  disk?: SourcePayload;
  invalidInput?: string;
  diagnostic?: { from: number; to: number };
  isColor: boolean;
  value: unknown;
  initialText: string;
  draftText: string;
  error: string;
  message: string;
  dirty: boolean;
  version: number;
  editSeq: number;
  loadSeq: number;
}

export function sourceText(src: SourcePayload): string {
  return src.text || isHexColor(src.value) ? String(src.value) : stringify(src.value).trimEnd();
}

export function canSave(draft: NodeDraftState) {
  return !!draft.source && !draft.saving && !draft.error && !draft.disk &&
    draft.initialText !== draft.draftText;
}

export function draftKey(pipelineId: string, nodeId: string): string {
  return `${pipelineId}::${nodeId}`;
}

export function isHexColor(value: unknown): value is string {
  return typeof value === 'string' && /^#[0-9a-f]{6}$/i.test(value.trim());
}

export function isNodeEditable(node: ResolvedNode): boolean {
  if (node.execution_class === 'loader') {
    const out = node.outputs[0]?.value_type;
    return out === 'text' || out === 'params';
  }
  return Object.keys(node.params).length > 0;
}

export interface DraftTransport {
  read(endpoint: string): Promise<SourcePayload>;
  save(endpoint: string, body: { revision: string; value: unknown }): Promise<void>;
}

export function browserDraftTransport(): DraftTransport {
  return {
    async read(endpoint: string) {
      const res = await fetch(endpoint, { cache: 'no-store' });
      const payload = await res.json();
      if (!res.ok) throw Error(payload.error ?? res.statusText);
      return payload as SourcePayload;
    },
    async save(endpoint: string, body: { revision: string; value: unknown }) {
      const token =
        document.querySelector<HTMLMetaElement>('meta[name="artflow-session"]')?.content ?? '';
      const res = await fetch(endpoint, {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          'X-Artflow-Session': token,
        },
        body: JSON.stringify(body),
      });
      if (!res.ok) {
        const msg = res.headers.get('content-type')?.includes('application/json')
          ? (await res.json()).error
          : await res.text();
        throw Error(msg || res.statusText);
      }
    },
  };
}

/** Shared per-node draft store synchronizing inline canvas card edits and inspector edits
 *  through one Git-safe revision & atomic commit flow. */
export class NodeDraftStore {
  private readonly drafts = new Map<string, NodeDraftState>();
  private readonly inflight = new Map<string, Promise<NodeDraftState>>();
  private readonly listeners = new Set<() => void>();
  private readonly transport: DraftTransport;
  private readonly onSavedCallback?: (pipelineId: string, nodeId: string) => void;

  constructor(
    transport: DraftTransport = browserDraftTransport(),
    onSaved?: (pipelineId: string, nodeId: string) => void
  ) {
    this.transport = transport;
    this.onSavedCallback = onSaved;
  }

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  private emit() {
    for (const fn of this.listeners) fn();
  }

  private recomputeDirty(state: NodeDraftState) {
    state.dirty = !!state.disk || state.saving || state.draftText !== state.initialText || !!state.error;
  }

  get(pipelineId: string, nodeId: string): NodeDraftState | undefined {
    return this.drafts.get(draftKey(pipelineId, nodeId));
  }

  isDirty(pipelineId: string, nodeId: string): boolean {
    return !!this.get(pipelineId, nodeId)?.dirty;
  }

  isSaving(pipelineId: string, nodeId: string): boolean {
    return !!this.get(pipelineId, nodeId)?.saving;
  }

  hasAnyDirty(): boolean {
    for (const d of this.drafts.values()) {
      if (d.dirty) return true;
    }
    return false;
  }

  hasAnySaving(): boolean {
    for (const d of this.drafts.values()) {
      if (d.saving) return true;
    }
    return false;
  }

  dirtyNodesFor(pipelineId?: string): NodeDraftState[] {
    return Array.from(this.drafts.values()).filter((d) => (!pipelineId || d.pipelineId === pipelineId) && d.dirty);
  }

  async ensureLoaded(pipelineId: string, nodeId: string, force = false): Promise<NodeDraftState> {
    const key = draftKey(pipelineId, nodeId);
    const existing = this.drafts.get(key);
    if (existing && existing.loaded && !force) return existing;
    if (existing?.dirty && !force) return existing;
    const pending = this.inflight.get(key);
    if (pending && !force) return pending;

    const endpoint = `/api/v1/pipelines/${encodeURIComponent(pipelineId)}/nodes/${encodeURIComponent(nodeId)}/source`;
    const state: NodeDraftState = existing ?? {
      key,
      pipelineId,
      nodeId,
      endpoint,
      loading: true,
      loaded: false,
      saving: false,
      isColor: false,
      value: undefined,
      initialText: '',
      draftText: '',
      error: '',
      message: '',
      dirty: false,
      version: 0,
      editSeq: 0,
      loadSeq: 0,
    };
    const reqEditSeq = state.editSeq;
    const reqLoadSeq = ++state.loadSeq;
    state.loading = true;
    if (!state.loaded) state.message = '';
    this.drafts.set(key, state);
    this.emit();

    let task!: Promise<NodeDraftState>;
    task = this.transport
      .read(endpoint)
      .then((src) => {
        if (reqLoadSeq !== state.loadSeq) return state;
        state.loading = false;
        // A read may finish after typing starts. Only compare revisions in that case.
        if (state.dirty || reqEditSeq !== state.editSeq) {
          if (!state.saving && state.source) {
            state.disk = state.source.revision !== src.revision ? src : undefined;
            this.recomputeDirty(state);
            this.emit();
          }
          return state;
        }
        state.source = src;
        state.isColor = !src.text && isHexColor(src.value);
        state.value = src.value;
        const text = sourceText(src);
        state.disk = undefined;
        state.invalidInput = undefined;
        state.diagnostic = undefined;
        state.initialText = text;
        state.draftText = text;
        state.error = '';
        state.message = '';
        state.loaded = true;
        state.version++;
        this.recomputeDirty(state);
        this.emit();
        return state;
      })
      .catch((err) => {
        if (reqLoadSeq === state.loadSeq) {
          state.loading = false;
          state.message = String(err);
          this.emit();
        }
        return state;
      })
      .finally(() => {
        if (this.inflight.get(key) === task) {
          this.inflight.delete(key);
        }
      });

    this.inflight.set(key, task);
    return task;
  }

  /** Refresh clean sources and compare dirty drafts with their current disk revision. */
  async reloadCleanDrafts(pipelineId?: string) {
    const jobs: Promise<unknown>[] = [];
    for (const d of this.drafts.values()) {
      if (pipelineId && d.pipelineId !== pipelineId) continue;
      if (!d.saving && d.loaded) {
        jobs.push(this.ensureLoaded(d.pipelineId, d.nodeId, true));
      }
    }
    await Promise.all(jobs);
  }

  setText(pipelineId: string, nodeId: string, nextText: string) {
    const state = this.get(pipelineId, nodeId);
    if (!state || !state.source || state.saving) return;
    state.editSeq++;
    state.draftText = nextText;
    state.value = nextText;
    state.error = '';
    state.message = '';
    this.recomputeDirty(state);
    this.emit();
  }

  setColor(pipelineId: string, nodeId: string, rawHex: string | null) {
    const state = this.get(pipelineId, nodeId);
    if (!state || !state.source || state.saving) return;
    state.editSeq++;
    if (!rawHex) {
      state.draftText = '';
      state.error = 'Enter a six-digit hex color';
      this.recomputeDirty(state);
      this.emit();
      return;
    }
    const clean = rawHex.trim().replace(/^#?/, '#').toLowerCase();
    if (!isHexColor(clean)) {
      state.draftText = rawHex;
      state.error = 'Enter a six-digit hex color';
      this.recomputeDirty(state);
      this.emit();
      return;
    }
    state.draftText = clean;
    state.value = clean;
    state.error = '';
    state.message = '';
    this.recomputeDirty(state);
    this.emit();
  }

  setStructuredValue(pipelineId: string, nodeId: string, nextValue: unknown, error = '', invalidInput?: string) {
    const state = this.get(pipelineId, nodeId);
    if (!state || !state.source || state.saving) return;
    state.editSeq++;
    state.value = nextValue;
    state.draftText = state.isColor || state.source.text ? String(nextValue) : stringify(nextValue).trimEnd();
    state.invalidInput = invalidInput;
    state.error = error;
    state.message = '';
    this.recomputeDirty(state);
    this.emit();
  }

  setYamlText(pipelineId: string, nodeId: string, rawYaml: string) {
    const state = this.get(pipelineId, nodeId);
    if (!state || !state.source || state.saving) return;
    state.editSeq++;
    state.draftText = rawYaml;
    state.diagnostic = undefined;
    state.message = '';
    try {
      const doc = parseDocument(rawYaml);
      const issue = doc.errors[0] ?? doc.warnings[0];
      if (issue) {
        const [from, to] = issue.pos;
        const pos = issue.linePos?.[0];
        state.diagnostic = { from: Math.min(from, rawYaml.length), to: Math.min(to, rawYaml.length) };
        const message = issue.message.split('\n')[0].replace(/ at line \d+, column \d+:?$/, '');
        state.error = pos ? `Line ${pos.line}, column ${pos.col} · ${message}` : message;
        this.recomputeDirty(state);
        this.emit();
        return;
      }
      const next = doc.toJS({ maxAliasCount: 0 });
      if (JSON.stringify(next) === JSON.stringify(state.source.value)) {
        if (rawYaml === state.initialText) {
          state.value = state.source.value;
          state.error = '';
        } else {
          state.error =
            'Change a value to save. Formatting and comments stay in the source file.';
        }
      } else {
        state.value = next;
        state.error = '';
      }
    } catch (e) {
      state.error = rawYaml === state.initialText ? '' : String(e).split('\n')[0];
    }
    this.recomputeDirty(state);
    this.emit();
  }

  discard(pipelineId: string, nodeId: string) {
    const state = this.get(pipelineId, nodeId);
    if (!state || state.saving) return;
    if (state.disk) {
      state.source = state.disk;
      state.isColor = !state.source.text && isHexColor(state.source.value);
      state.initialText = sourceText(state.source);
      state.disk = undefined;
    }
    state.invalidInput = undefined;
    state.diagnostic = undefined;
    if (state.source) {
      state.value = state.source.value;
      state.draftText = state.initialText;
    }
    state.error = '';
    state.message = '';
    state.editSeq++;
    state.version++;
    this.recomputeDirty(state);
    this.emit();
    void this.ensureLoaded(pipelineId, nodeId, true);
  }

  async save(pipelineId: string, nodeId: string): Promise<boolean> {
    const state = this.get(pipelineId, nodeId);
    if (!state?.source || !canSave(state)) {
      return false;
    }
    state.saving = true;
    state.message = '';
    this.recomputeDirty(state);
    this.emit();
    try {
      const payloadValue =
        state.source.text || state.isColor
          ? state.value
          : parseDocument(state.draftText).toJS({ maxAliasCount: 0 });
      await this.transport.save(state.endpoint, {
        revision: state.source.revision,
        value: payloadValue,
      });
      state.initialText = state.draftText;
      state.value = payloadValue;
      state.error = '';
      state.message = '';
      state.saving = false;
      this.recomputeDirty(state);
      this.emit();
      await this.ensureLoaded(pipelineId, nodeId, true);
      this.onSavedCallback?.(pipelineId, nodeId);
      return true;
    } catch (e) {
      state.saving = false;
      state.message = String(e);
      this.recomputeDirty(state);
      this.emit();
      await this.ensureLoaded(pipelineId, nodeId, true);
      return false;
    }
  }
}
