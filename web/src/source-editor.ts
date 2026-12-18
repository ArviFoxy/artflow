import { LitElement, html, nothing } from 'lit';
import { customElement, property } from 'lit/decorators.js';
import { basicSetup } from 'codemirror';
import { EditorView } from '@codemirror/view';
import { yaml } from '@codemirror/lang-yaml';
import { linter } from '@codemirror/lint';
import { oneDark } from '@codemirror/theme-one-dark';
import { parseDocument } from 'yaml';
import { diffLines } from 'diff';
import type { ContentPreview, ColorSwatch, ResolvedNode } from './types';
import type { NodeDraftStore } from './drafts';
import { getNodeUi, getValueUi, type NodeEditorContext } from './node-ui';
import './editor.css';

function stopScrollableWheel(event: WheelEvent) {
  const el = event.currentTarget as HTMLElement;
  if (!event.ctrlKey && el.scrollHeight > el.clientHeight) {
    event.stopPropagation();
  }
}

function stopEditorKeys(event: KeyboardEvent) {
  if (event.key === 'Enter' || event.key === 'Escape') {
    event.stopPropagation();
    if (event.key === 'Escape') (event.currentTarget as HTMLElement).blur();
  }
}

@customElement('source-editor')
export class SourceEditor extends LitElement {
  protected createRenderRoot() {
    return this;
  }

  @property() pipelineId = '';
  @property({ attribute: false }) node!: ResolvedNode;
  @property({ attribute: false }) drafts!: NodeDraftStore;
  @property({ attribute: false }) swatches: ColorSwatch[] = [];
  @property() mode: 'card' | 'inspector' = 'inspector';
  @property({ attribute: false }) fallbackPreview?: ContentPreview;

  private unsubscribe?: () => void;
  private editor?: EditorView;
  private editorMountKey = '';
  private syncingCm = false;
  private customEditor?: { key: string; el: HTMLElement };

  connectedCallback() {
    super.connectedCallback();
    this.attachStore();
  }

  disconnectedCallback() {
    this.unsubscribe?.();
    this.unsubscribe = undefined;
    this.destroyCodeMirror();
    super.disconnectedCallback();
  }

  private attachStore() {
    this.unsubscribe?.();
    if (!this.drafts) return;
    this.unsubscribe = this.drafts.subscribe(() => this.requestUpdate());
    if (this.pipelineId && this.node) {
      void this.drafts.ensureLoaded(this.pipelineId, this.node.id);
    }
  }

  private destroyCodeMirror() {
    this.editor?.destroy();
    this.editor = undefined;
    this.editorMountKey = '';
  }

  protected updated(changed: Map<string, unknown>) {
    if (changed.has('drafts')) {
      this.attachStore();
    } else if ((changed.has('pipelineId') || changed.has('node')) && this.pipelineId && this.node && this.drafts) {
      void this.drafts.ensureLoaded(this.pipelineId, this.node.id);
    }

    const draft = this.drafts?.get(this.pipelineId, this.node?.id ?? '');
    if (!draft?.source || this.mode !== 'inspector') {
      this.destroyCodeMirror();
      return;
    }

    const nodeUi = getNodeUi(this.node);
    const valueUi = draft.isColor ? getValueUi('color') : undefined;
    const usesCustom = !!(nodeUi?.createEditor || valueUi?.createEditor);
    const needsCodeMirror = !usesCustom && !draft.source.text;

    if (!needsCodeMirror) {
      this.destroyCodeMirror();
      return;
    }

    const host = this.querySelector<HTMLElement>('.yaml-editor');
    if (!host) return;

    const mountKey = `${this.pipelineId}::${this.node.id}`;
    if (!this.editor || this.editorMountKey !== mountKey || !host.contains(this.editor.dom)) {
      this.destroyCodeMirror();
      this.editorMountKey = mountKey;
      const pid = this.pipelineId;
      const nid = this.node.id;
      this.editor = new EditorView({
        parent: host,
        doc: draft.draftText,
        extensions: [
          basicSetup,
          yaml(),
          oneDark,
          EditorView.lineWrapping,
          EditorView.domEventHandlers({
            keydown(event) {
              if (event.key === 'Escape') {
                event.stopPropagation();
              }
            },
          }),
          linter((view) =>
            parseDocument(view.state.doc.toString()).errors.map((e) => ({
              from: e.pos[0],
              to: Math.min(view.state.doc.length, e.pos[1]),
              severity: 'error',
              message: e.message,
            }))
          ),
          EditorView.updateListener.of((update) => {
            if (update.docChanged && !this.syncingCm) {
              this.drafts.setYamlText(pid, nid, update.state.doc.toString());
            }
          }),
        ],
      });
    } else {
      const currentDoc = this.editor.state.doc.toString();
      if (currentDoc !== draft.draftText) {
        this.syncingCm = true;
        this.editor.dispatch({
          changes: { from: 0, to: currentDoc.length, insert: draft.draftText },
        });
        this.syncingCm = false;
      }
    }
  }

  private renderFallbackCard() {
    const p = this.fallbackPreview;
    if (!p) return nothing;
    if (p.kind === 'color') {
      return html`<div class="swatch-bar" style="background:${p.hex}"><span>${p.hex}</span></div>`;
    }
    if (p.kind === 'text' || p.kind === 'yaml') {
      if (!p.text.trim()) return html`<div class="empty-text">Empty</div>`;
      return html`<pre class="node-content ${p.kind}">${p.text}</pre>`;
    }
    return nothing;
  }

  render() {
    if (!this.node || !this.drafts) return nothing;
    const draft = this.drafts.get(this.pipelineId, this.node.id);
    if (!draft?.source) {
      if (this.mode === 'card') return this.renderFallbackCard();
      return html`<div class="edit-inline">
        ${draft?.message
          ? html`<p role="alert">${draft.message}</p>`
          : html`<div class="source-file">Loading source...</div>`}
      </div>`;
    }

    const src = draft.source;
    const nodeUi = getNodeUi(this.node);
    const valueUi = draft.isColor ? getValueUi('color') : undefined;
    const editorContrib = nodeUi?.createEditor ? nodeUi : valueUi?.createEditor ? valueUi : undefined;

    let customEl: HTMLElement | null = null;
    if (editorContrib?.createEditor) {
      const ctx: NodeEditorContext = {
        pipelineId: this.pipelineId,
        node: this.node,
        draft,
        drafts: this.drafts,
        swatches: this.swatches,
        mode: this.mode,
      };
      const key = `${this.pipelineId}::${this.node.id}::${this.mode}`;
      if (this.customEditor?.key === key) {
        editorContrib.updateEditor?.(this.customEditor.el, ctx);
        customEl = this.customEditor.el;
      } else {
        const created = editorContrib.createEditor(ctx);
        this.customEditor = created ? { key, el: created } : undefined;
        customEl = created;
      }
    } else {
      this.customEditor = undefined;
    }

    if (this.mode === 'card') {
      if (customEl) return html`<div class="card-editor" ?inert=${draft.saving}>${customEl}</div>`;
      if (src.text) {
        return html`<div class="card-editor" ?inert=${draft.saving}>
          <textarea
            class="card-inline-text"
            aria-label=${this.node.title}
            placeholder="Empty"
            .value=${draft.draftText}
            @wheel=${stopScrollableWheel}
            @keydown=${stopEditorKeys}
            @input=${(e: Event) =>
              this.drafts.setText(
                this.pipelineId,
                this.node.id,
                (e.currentTarget as HTMLTextAreaElement).value
              )}
          ></textarea>
        </div>`;
      }
      return html`<div class="card-editor" ?inert=${draft.saving}>
        <textarea
          class="card-inline-yaml"
          aria-label=${this.node.title}
          spellcheck="false"
          .value=${draft.draftText}
          @wheel=${stopScrollableWheel}
          @keydown=${stopEditorKeys}
          @input=${(e: Event) =>
            this.drafts.setYamlText(
              this.pipelineId,
              this.node.id,
              (e.currentTarget as HTMLTextAreaElement).value
            )}
        ></textarea>
      </div>`;
    }

    const changed = draft.initialText !== draft.draftText;
    const hideDiff = draft.isColor || !!nodeUi?.wideInspector;

    return html`<div class="edit-inline">
      <div class="source-file">${src.file}</div>
      <div class="edit-body" ?inert=${draft.saving}>
        ${customEl
          ? customEl
          : src.text
            ? html`<textarea
                aria-label=${this.node.title}
                placeholder="Empty"
                .value=${draft.draftText}
                @keydown=${stopEditorKeys}
                @input=${(e: Event) =>
                  this.drafts.setText(
                    this.pipelineId,
                    this.node.id,
                    (e.currentTarget as HTMLTextAreaElement).value
                  )}
              ></textarea>`
            : html`<div class="yaml-editor"></div>`}
        ${changed && !hideDiff
          ? html`<details>
              <summary>Review changes</summary>
              <pre class="edit-diff">${diffLines(draft.initialText, draft.draftText).map(
                (p) => html`<span class=${p.added ? 'add' : p.removed ? 'del' : ''}>${p.value}</span>`
              )}</pre>
            </details>`
          : nothing}
      </div>
      ${draft.error || draft.message
        ? html`<p role="alert">${draft.error || draft.message}</p>`
        : nothing}
      ${changed || draft.error
        ? html`<footer>
            <button
              ?disabled=${draft.saving}
              @click=${() => this.drafts.discard(this.pipelineId, this.node.id)}
            >
              Discard
            </button>
            <button
              class="primary"
              ?disabled=${!changed || !!draft.error || draft.saving}
              @click=${() => void this.drafts.save(this.pipelineId, this.node.id)}
            >
              ${draft.saving ? 'Saving...' : 'Save & commit'}
            </button>
          </footer>`
        : nothing}
    </div>`;
  }
}
