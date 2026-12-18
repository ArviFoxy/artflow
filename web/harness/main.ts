import { html, render } from 'lit';
import { initArtflowTheme } from '../src/theme';
import { nodeSize } from '../src/node-ui';
import { NodeDraftStore, type DraftTransport, type SourcePayload } from '../src/drafts';
import { draftActions } from '../src/draft-actions';
import '../src/graph-node';
import '../src/source-editor';
import '../src/direction-dial';
import '../src/scalar-control';
import '../src/color-studio';
import '../src/image-comparison';
import {
  CARD_FIXTURES,
  SAMPLE_BADGE_A,
  SAMPLE_BADGE_B,
  SAMPLE_SWATCHES,
  type CardFixture,
  type SheetId,
} from './fixtures';

initArtflowTheme();

const harnessCss = document.createElement('style');
harnessCss.textContent = `
  body { background: var(--page); color: #eef2f7; padding: 20px; }
  .h-nav { display: flex; gap: 8px; flex-wrap: wrap; align-items: center; margin-bottom: 18px;
    padding-bottom: 12px; border-bottom: 1px solid var(--border); }
  .h-nav strong { font-size: 15px; margin-right: 8px; }
  .h-nav a { color: #b9c3d1; text-decoration: none; padding: 4px 10px; border-radius: 8px;
    background: var(--raised); font-size: 13px; }
  .h-nav a.active { background: #30423f; color: #a2f5d4; }
  .h-grid { display: flex; flex-wrap: wrap; gap: 22px; align-items: flex-start; }
  .h-tile { background: #141820; border: 1px solid #262d39; border-radius: 14px; padding: 14px 20px 18px; }
  .h-tile-title { font-size: 12px; color: var(--muted); margin: 0 0 12px; font-family: Consolas, monospace; }
  .h-card-stage { position: relative; }
  .h-widget-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(360px, 1fr)); gap: 20px; }
  .h-widget-box { background: var(--panel); border: 1px solid var(--border); border-radius: 14px;
    padding: 16px 20px; container-type: inline-size; }
  .h-widget-box.wide { grid-column: span 2; }
  @media (max-width: 900px) { .h-widget-box.wide { grid-column: span 1; } }
`;
document.head.appendChild(harnessCss);

function createMemoryStore(fixtures: CardFixture[]): {
  store: NodeDraftStore;
  saved: Array<{ endpoint: string; value: unknown }>;
} {
  const sources = new Map<string, SourcePayload>();
  for (const f of fixtures) {
    if (f.source) {
      sources.set(`/api/v1/pipelines/harness/nodes/${encodeURIComponent(f.node.id)}/source`, {
        ...f.source,
      });
    }
  }
  const saved: Array<{ endpoint: string; value: unknown }> = [];
  const transport: DraftTransport = {
    async read(endpoint) {
      const hit = sources.get(endpoint);
      if (!hit) throw Error(`Missing harness source: ${endpoint}`);
      return structuredClone(hit);
    },
    async save(endpoint, body) {
      saved.push({ endpoint, value: body.value });
      const prev = sources.get(endpoint);
      if (prev) {
        sources.set(endpoint, { ...prev, revision: `${prev.revision}-saved`, value: body.value });
      }
    },
  };
  return { store: new NodeDraftStore(transport), saved };
}

async function mountCardSheet(root: HTMLElement, fixtures: CardFixture[], sheet: string) {
  const { store, saved } = createMemoryStore(fixtures);
  (window as unknown as Record<string, unknown>).__harnessSaved = saved;
  (window as unknown as Record<string, unknown>).__harnessStore = store;

  await Promise.all(
    fixtures.filter((f) => f.source).map((f) => store.ensureLoaded('harness', f.node.id))
  );
  for (const f of fixtures) {
    if (!f.dirtyEdit) continue;
    if (f.dirtyEdit.kind === 'text') store.setText('harness', f.node.id, f.dirtyEdit.value);
    if (f.dirtyEdit.kind === 'yaml') store.setYamlText('harness', f.node.id, f.dirtyEdit.value);
    if (f.dirtyEdit.kind === 'color') store.setColor('harness', f.node.id, f.dirtyEdit.value);
  }

  const draw = () => {
    render(
      html`
        <nav class="h-nav">
          <strong>Artflow Harness</strong>
          ${(['cards-text', 'cards-controls', 'cards-status', 'widgets'] as SheetId[]).map(
            (s) => html`<a href="?sheet=${s}" class=${sheet === s ? 'active' : ''}>${s}</a>`
          )}
        </nav>
        <main class="h-grid" data-sheet=${sheet}>
          ${fixtures.map((f) => {
            const sz = nodeSize(f.node, f.content, !!f.imageUrl);
            const draft = store.get('harness', f.node.id);
            return html`
              <section
                class="h-tile"
                data-fixture=${f.id}
                data-expect-scroll=${f.expectScroll ? 'true' : 'false'}
              >
                <div class="h-tile-title">${f.id} — ${f.label}</div>
                <div
                  class="h-card-stage"
                  style="width:${sz.w + 20}px; height:${sz.h + 8}px; padding-left:10px;"
                >
                  <graph-node
                    pipelineId="harness"
                    .node=${f.node}
                    .rect=${{ x: 10, y: 0, ...sz }}
                    .contentPreview=${f.content}
                    .imageUrl=${f.imageUrl}
                    .drafts=${store}
                    .draft=${draft}
                    .draftVersion=${draft?.version ?? 0}
                    .draftEditSeq=${draft?.editSeq ?? 0}
                    .draftDirty=${!!draft?.dirty}
                    .swatches=${SAMPLE_SWATCHES}
                    .historical=${!!f.historical}
                    .status=${f.status ?? 'idle'}
                    .selected=${!!f.selected}
                    .stale=${!!f.stale}
                  ></graph-node>
                </div>
                ${draft?.dirty ? draftActions(store, draft) : null}
              </section>
            `;
          })}
        </main>
      `,
      root
    );
  };
  store.subscribe(draw);
  draw();
}

async function mountWidgetsSheet(root: HTMLElement, onlyId?: string) {
  const yamlFixture = CARD_FIXTURES.find((f) => f.id === 'yaml-3-lines')!;
  const textFixture = CARD_FIXTURES.find((f) => f.id === 'text-empty-editable')!;
  const { store, saved } = createMemoryStore([yamlFixture, textFixture]);
  (window as unknown as Record<string, unknown>).__harnessSaved = saved;
  (window as unknown as Record<string, unknown>).__harnessStore = store;
  await store.ensureLoaded('harness', yamlFixture.node.id);
  await store.ensureLoaded('harness', textFixture.node.id);

  let dialAngles = { azimuth: 132, elevation: 42 };
  let scalarParams = { value: 6.5, min: 0, max: 12, step: 0.5, unit: 'px' };
  let studioHex = '#ffd91a';

  const show = (id: string) => !onlyId || onlyId === id;

  const draw = () => {
    render(
      html`
        <nav class="h-nav">
          <strong>Artflow Harness</strong>
          ${(['cards-text', 'cards-controls', 'cards-status', 'widgets'] as SheetId[]).map(
            (s) => html`<a href="?sheet=${s}" class=${s === 'widgets' ? 'active' : ''}>${s}</a>`
          )}
        </nav>
        <main class="h-widget-grid" data-sheet="widgets">
          ${show('widget-direction-dial')
            ? html`<section class="h-widget-box" data-fixture="widget-direction-dial">
                <div class="h-tile-title">widget-direction-dial — Editable 3D DirectionDial</div>
                <direction-dial
                  editable
                  .angles=${dialAngles}
                  @direction-change=${(e: CustomEvent<{ azimuth: number; elevation: number }>) => {
                    dialAngles = e.detail;
                    draw();
                  }}
                ></direction-dial>
              </section>`
            : ''}
          ${show('widget-scalar-control')
            ? html`<section class="h-widget-box" data-fixture="widget-scalar-control">
                <div class="h-tile-title">widget-scalar-control — Bounded ScalarControl</div>
                <scalar-control
                  .params=${scalarParams}
                  @scalar-change=${(e: CustomEvent<typeof scalarParams>) => {
                    scalarParams = e.detail;
                    draw();
                  }}
                ></scalar-control>
              </section>`
            : ''}
          ${show('widget-color-studio')
            ? html`<section class="h-widget-box wide" data-fixture="widget-color-studio">
                <div class="h-tile-title">widget-color-studio — OKLCH ColorStudio</div>
                <color-studio
                  initial="#38bdf8"
                  .current=${studioHex}
                  .swatches=${SAMPLE_SWATCHES}
                  @picked=${(e: CustomEvent<string | null>) => {
                    if (e.detail) {
                      studioHex = e.detail;
                      draw();
                    }
                  }}
                ></color-studio>
              </section>`
            : ''}
          ${show('widget-source-editor-yaml')
            ? html`<section class="h-widget-box" data-fixture="widget-source-editor-yaml">
                <div class="h-tile-title">widget-source-editor-yaml — CodeMirror YAML Inspector</div>
                <source-editor
                  pipelineId="harness"
                  .node=${yamlFixture.node}
                  .drafts=${store}
                  .swatches=${SAMPLE_SWATCHES}
                  mode="inspector"
                ></source-editor>
              </section>`
            : ''}
          ${show('widget-source-editor-text')
            ? html`<section class="h-widget-box" data-fixture="widget-source-editor-text">
                <div class="h-tile-title">widget-source-editor-text — Empty Text Inspector</div>
                <source-editor
                  pipelineId="harness"
                  .node=${textFixture.node}
                  .drafts=${store}
                  .swatches=${SAMPLE_SWATCHES}
                  mode="inspector"
                ></source-editor>
              </section>`
            : ''}
          ${show('widget-image-comparison')
            ? html`<section class="h-widget-box" data-fixture="widget-image-comparison">
                <div class="h-tile-title">widget-image-comparison — Before / After Comparison</div>
                <image-comparison
                  heading="Badge Variant"
                  .beforeUrl=${SAMPLE_BADGE_A}
                  .afterUrl=${SAMPLE_BADGE_B}
                  bgClass="bg-checker"
                  .stale=${true}
                ></image-comparison>
              </section>`
            : ''}
        </main>
      `,
      root
    );
  };
  store.subscribe(draw);
  draw();
}

const params = new URLSearchParams(window.location.search);
const root = document.getElementById('root')!;
const fixtureId = params.get('fixture');
const sheet = (params.get('sheet') as SheetId | null) ?? 'cards-text';

if (fixtureId?.startsWith('widget-')) {
  void mountWidgetsSheet(root, fixtureId);
} else if (fixtureId) {
  const one = CARD_FIXTURES.filter((f) => f.id === fixtureId);
  void mountCardSheet(root, one, one[0]?.sheet ?? 'cards-text');
} else if (sheet === 'widgets') {
  void mountWidgetsSheet(root);
} else {
  const group = CARD_FIXTURES.filter((f) => f.sheet === sheet);
  void mountCardSheet(root, group, sheet);
}
