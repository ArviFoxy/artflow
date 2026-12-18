import { html, nothing } from 'lit';
import { diffLines } from 'diff';
import { canSave, sourceText, type NodeDraftState, type NodeDraftStore } from './drafts';

async function copyDraft(event: Event, draft: NodeDraftState) {
  const button = event.currentTarget as HTMLButtonElement;
  const text = draft.invalidInput ?? draft.draftText;
  try {
    await navigator.clipboard.writeText(text);
    button.textContent = 'Copied';
  } catch {
    window.prompt('Copy your draft', text);
  }
  window.setTimeout(() => (button.textContent = 'Copy my draft'), 1600);
}

export function draftActions(store: NodeDraftStore, draft: NodeDraftState, jump: unknown = nothing) {
  const { pipelineId, nodeId, saving, disk } = draft;
  return html`
    ${disk ? html`<div class="conflict">
      <strong>Source changed on disk</strong>
      <details>
        <summary>Review disk changes</summary>
        <pre class="edit-diff">${diffLines(draft.initialText, sourceText(disk)).map(
          part => html`<span class=${part.added ? 'add' : part.removed ? 'del' : ''}>${part.value}</span>`
        )}</pre>
      </details>
    </div>` : nothing}
    ${draft.error || (!disk && draft.message)
      ? html`<div class="draft-error" role="alert">${draft.error || draft.message}</div>`
      : nothing}
    <div class="draft-actions">
      ${jump}
      ${disk ? html`<button @click=${(event: Event) => copyDraft(event, draft)}>Copy my draft</button>` : nothing}
      <button ?disabled=${saving} @click=${() => store.discard(pipelineId, nodeId)}>
        ${disk ? 'Reload from disk' : 'Discard'}
      </button>
      ${disk ? nothing : html`<button class="primary" ?disabled=${!canSave(draft)}
        @click=${() => store.save(pipelineId, nodeId)}>${saving ? 'Saving…' : 'Save & commit'}</button>`}
    </div>
  `;
}
