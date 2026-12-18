import { test } from 'node:test';
import assert from 'node:assert/strict';
import { isNodeEditable, NodeDraftStore } from '../src/drafts.ts';
import {
  cardHeaderHeight,
  cardStatus,
  clearNodeUiRegistry,
  fileKind,
  getNodeUi,
  getValueUi,
  modelRowHeight,
  nodeKind,
  nodeProvider,
  nodeSize,
  pipelineColors,
  registerNodeUi,
  registerValueUi,
  resolvePreviewBg,
  textBodyHeight,
  yamlBodyHeight,
} from '../src/node-ui.ts';

function makeNode(overrides = {}) {
  return {
    id: 'n1',
    title: 'Node 1',
    uses: 'custom.node@1',
    category: 'Local',
    execution_class: 'local',
    inputs: [],
    outputs: [],
    bindings: {},
    params: {},
    ...overrides,
  };
}

test('node kinds follow the execution class and bound or required inputs of any pack', () => {
  const input = { name: 'tint', optional: true };
  assert.equal(nodeKind(makeNode()), 'inline');
  assert.equal(nodeKind(makeNode({ inputs: [input] })), 'inline');
  assert.equal(nodeKind(makeNode({ inputs: [input], bindings: { tint: [{}] } })), 'transform');
  assert.equal(nodeKind(makeNode({ inputs: [{ ...input, optional: false }] })), 'transform');
  for (const [value_type, kind] of Object.entries({ text: 'Text', params: 'YAML', image: 'Image', bytes: 'Asset' })) {
    const file = makeNode({ execution_class: 'loader', outputs: [{ value_type }] });
    assert.equal(nodeKind(file), 'loader');
    assert.equal(fileKind(file), kind);
  }
  const ai = makeNode({ execution_class: 'provider', uses: 'studio.generate@1' });
  assert.equal(nodeKind(ai), 'provider');
  assert.equal(nodeProvider(ai), 'studio');
  const size = nodeSize(ai, undefined, true);
  assert.equal(size.h, cardHeaderHeight(ai) + modelRowHeight + size.thumbH + 8);
});

test('card status distinguishes uncertain dispatches from known failures', () => {
  const failed = { status: 'failed' };
  assert.equal(cardStatus(failed, { outcome: 'unknown' }), 'unknown');
  assert.equal(cardStatus(failed, { outcome: 'rejected' }), 'failed');
  assert.equal(cardStatus(undefined, { outcome: 'dispatched' }), 'dispatched');
  assert.equal(cardStatus(failed), 'failed');
  assert.equal(cardStatus(), 'idle');
});

test('NodeDraftStore isolates per-node drafts and preserves dirty nodes on clean reload', async () => {
  const remote = {
    '/api/v1/pipelines/p/nodes/a/source': {
      file: 'palette.yml',
      revision: 'rev-a-1',
      text: false,
      value: '#112233',
    },
    '/api/v1/pipelines/p/nodes/b/source': {
      file: 'palette.yml',
      revision: 'rev-b-1',
      text: false,
      value: '#445566',
    },
  };
  const saved = [];
  const transport = {
    async read(endpoint) {
      return structuredClone(remote[endpoint]);
    },
    async save(endpoint, body) {
      saved.push({ endpoint, body });
      remote[endpoint] = {
        ...remote[endpoint],
        revision: remote[endpoint].revision + '-next',
        value: body.value,
      };
    },
  };

  const store = new NodeDraftStore(transport);
  await store.ensureLoaded('p', 'a');
  await store.ensureLoaded('p', 'b');

  // Edit node `a` only; node `b` stays clean.
  store.setColor('p', 'a', '#ffaa00');
  assert.equal(store.isDirty('p', 'a'), true);
  assert.equal(store.isDirty('p', 'b'), false);
  assert.equal(store.dirtyNodesFor('p').length, 1);

  // External disk edit updates both remote payloads; clean reload refreshes `b` without clobbering `a`.
  remote['/api/v1/pipelines/p/nodes/a/source'].value = '#999999';
  remote['/api/v1/pipelines/p/nodes/b/source'].value = '#778899';
  await store.reloadCleanDrafts('p');
  assert.equal(store.get('p', 'a').value, '#ffaa00');
  assert.equal(store.get('p', 'b').value, '#778899');
  assert.equal(store.isDirty('p', 'b'), false);

  // Save `a` sends its original revision and clears its dirty flag.
  const ok = await store.save('p', 'a');
  assert.equal(ok, true);
  assert.equal(saved.length, 1);
  assert.equal(saved[0].body.revision, 'rev-a-1');
  assert.equal(saved[0].body.value, '#ffaa00');
  assert.equal(store.isDirty('p', 'a'), false);
  assert.equal(store.get('p', 'a').source.revision, 'rev-a-1-next');

  // Discard restores saved value.
  store.setColor('p', 'a', 'not-a-color');
  assert.equal(store.isDirty('p', 'a'), true);
  assert.ok(store.get('p', 'a').error);
  store.discard('p', 'a');
  assert.equal(store.isDirty('p', 'a'), false);
  assert.equal(store.get('p', 'a').value, '#ffaa00');
});

test('Node UI registry resolves ui override before uses and wildcard value media types', () => {
  clearNodeUiRegistry();
  const baseContrib = { cardSize: () => ({ w: 200 }) };
  const customContrib = { cardSize: () => ({ w: 320 }), inlineInspector: true };
  registerNodeUi('custom.node@1', baseContrib);
  registerNodeUi('custom.special', customContrib);

  assert.equal(getNodeUi(makeNode({ uses: 'custom.node@1' })), baseContrib);
  assert.equal(
    getNodeUi(makeNode({ uses: 'custom.node@1', ui: 'custom.special' })),
    customContrib
  );

  const audioUi = { createPreview: () => null };
  registerValueUi('audio/*', audioUi);
  assert.equal(getValueUi('audio/wav'), audioUi);
  assert.equal(getValueUi('model/gltf-binary'), undefined);
});

test('pipelineColors and resolvePreviewBg track live pipeline swatches without hardcoded presets', () => {
  const pipe = {
    id: 'demo',
    path: 'demo/pipeline.yml',
    nodes: {
      bg: makeNode({ id: 'bg', title: 'Backdrop' }),
      fg: makeNode({ id: 'fg', title: 'Accent' }),
      txt: makeNode({ id: 'txt', title: 'Notes' }),
    },
    edges: [],
    topo_order: ['bg', 'fg', 'txt'],
    targets: {},
  };
  const previews = {
    bg: { kind: 'color', hex: '#1e3a5f' },
    fg: { kind: 'color', hex: '#f4a261' },
    txt: { kind: 'text', text: 'hello' },
  };
  const swatches = pipelineColors(pipe, previews);
  assert.deepEqual(swatches, [
    { id: 'bg', label: 'Backdrop', hex: '#1e3a5f' },
    { id: 'fg', label: 'Accent', hex: '#f4a261' },
  ]);
  assert.deepEqual(resolvePreviewBg('dark', swatches), { cls: 'bg-dark', style: '' });
  assert.deepEqual(resolvePreviewBg({ node: 'bg' }, swatches), {
    cls: '',
    style: 'background:#1e3a5f',
  });
  // Falls back cleanly to checker if the referenced color node was removed.
  assert.deepEqual(resolvePreviewBg({ node: 'deleted' }, swatches), {
    cls: 'bg-checker',
    style: '',
  });
});

test('isNodeEditable decides strictly from ValueType and params with zero hardcoded type names', () => {
  assert.equal(
    isNodeEditable(
      makeNode({
        execution_class: 'loader',
        outputs: [{ name: 'rgba', value_type: 'image', optional: false }],
      })
    ),
    false
  );
  assert.equal(
    isNodeEditable(
      makeNode({
        execution_class: 'loader',
        outputs: [{ name: 'params', value_type: 'params', optional: false }],
      })
    ),
    true
  );
  assert.equal(
    isNodeEditable(
      makeNode({
        execution_class: 'loader',
        outputs: [{ name: 'text', value_type: 'text', optional: false }],
      })
    ),
    true
  );
  assert.equal(
    isNodeEditable(makeNode({ execution_class: 'local', params: { value: 42 } })),
    true
  );
  assert.equal(
    isNodeEditable(makeNode({ execution_class: 'local', params: {} })),
    false
  );
});

test('Forced draft reload never overwrites keystrokes typed while request is in flight', async () => {
  let resolveReload;
  let calls = 0;
  const transport = {
    async read() {
      calls++;
      if (calls === 1) {
        return { file: 'prompt.txt', revision: 'r1', text: true, value: 'initial' };
      }
      return new Promise((res) => {
        resolveReload = res;
      });
    },
    async save() {},
  };

  const store = new NodeDraftStore(transport);
  await store.ensureLoaded('p', 'prompt');
  const reloadPromise = store.reloadCleanDrafts('p');

  // User starts typing while forced reload is still in flight.
  store.setText('p', 'prompt', 'user typing');
  resolveReload({ file: 'prompt.txt', revision: 'r2', text: true, value: 'stale disk' });
  await reloadPromise;

  assert.equal(store.get('p', 'prompt').draftText, 'user typing');
  assert.equal(store.isDirty('p', 'prompt'), true);
});

test('pipelineColors reflects live unsaved color drafts for preview background swatches', async () => {
  const store = new NodeDraftStore({
    async read() {
      return { file: 'palette.yml', revision: 'r1', text: false, value: '#1e3a5f' };
    },
    async save() {},
  });
  await store.ensureLoaded('demo', 'bg');
  store.setColor('demo', 'bg', '#22cc88');

  const pipe = {
    id: 'demo',
    path: 'demo/pipeline.yml',
    nodes: { bg: makeNode({ id: 'bg', title: 'Backdrop' }) },
    edges: [],
    topo_order: ['bg'],
    targets: {},
  };
  const previews = { bg: { kind: 'color', hex: '#1e3a5f' } };
  const swatches = pipelineColors(pipe, previews, store);
  assert.deepEqual(swatches, [{ id: 'bg', label: 'Backdrop', hex: '#22cc88' }]);
  assert.deepEqual(resolvePreviewBg({ node: 'bg' }, swatches), {
    cls: '',
    style: 'background:#22cc88',
  });
});

test('nodeSize reserves full inline-editor height for empty text loaders and multi-line YAML', () => {
  clearNodeUiRegistry();
  const emptyLoader = makeNode({
    uses: 'core.load_text@1',
    execution_class: 'loader',
    outputs: [{ name: 'text', value_type: 'text', optional: false }],
  });
  const emptySize = nodeSize(emptyLoader, { kind: 'text', text: '' }, false);
  assert.equal(emptySize.w, 300);
  assert.equal(emptySize.h, cardHeaderHeight(emptyLoader) + textBodyHeight('', true));
  assert.ok(emptySize.h >= 120, 'empty editable text card must fit a compact inline textarea');

  // Even if preview content is missing, a text loader still reserves editable card dimensions.
  assert.deepEqual(nodeSize(emptyLoader, undefined, false), emptySize);

  // Short vs long editable text scales smoothly up to the capped scrollable height.
  const shortSize = nodeSize(emptyLoader, { kind: 'text', text: 'Make it energized.' }, false);
  const twoLinesWithTrailing = nodeSize(emptyLoader, { kind: 'text', text: 'Line one\nLine two\n' }, false);
  const longText = Array.from({ length: 15 }, (_, i) => `Line ${i} of a long prompt`).join('\n');
  const longSize = nodeSize(emptyLoader, { kind: 'text', text: longText }, false);
  assert.equal(shortSize.h, cardHeaderHeight(emptyLoader) + textBodyHeight('Make it energized.', true));
  assert.ok(twoLinesWithTrailing.h > shortSize.h, 'trailing newline on 2-line editable text needs 3rd visual line');
  assert.ok(longSize.h > twoLinesWithTrailing.h);
  assert.equal(longSize.h, cardHeaderHeight(emptyLoader) + 169);

  // Read-only empty computed text stays compact.
  const emptyComputed = makeNode({
    uses: 'text.format@1',
    execution_class: 'local',
    outputs: [{ name: 'text', value_type: 'text', optional: false }],
  });
  assert.equal(
    nodeSize(emptyComputed, { kind: 'text', text: '' }, false).h,
    cardHeaderHeight(emptyComputed) + 36
  );

  // YAML loader ignores trailing newlines and accounts for long wrapping lines up to 10 lines.
  const yamlLoader = makeNode({
    uses: 'core.load_yaml@1',
    execution_class: 'loader',
    outputs: [{ name: 'params', value_type: 'params', optional: false }],
  });
  const twoLine = nodeSize(yamlLoader, { kind: 'yaml', text: 'a: 1\nb: 2\n' }, false);
  const threeLine = nodeSize(yamlLoader, { kind: 'yaml', text: 'a: 1\nb: 2\nc: 3\n' }, false);
  const wrappingLine = nodeSize(
    yamlLoader,
    { kind: 'yaml', text: 'description: a very long yaml scalar that wraps onto multiple lines\n' },
    false
  );
  assert.equal(threeLine.h - twoLine.h, 18);
  assert.equal(twoLine.h, cardHeaderHeight(yamlLoader) + yamlBodyHeight('a: 1\nb: 2\n'));
  assert.ok(wrappingLine.h >= threeLine.h, 'wrapping YAML line must reserve wrapped line height');
});

test('NodeDraftStore trims trailing YAML newlines to avoid phantom lines in inline editors', async () => {
  const store = new NodeDraftStore({
    async read() {
      return {
        file: 'forms.yml',
        revision: 'r1',
        text: false,
        value: { resolution: 512, yaw: 0 },
      };
    },
    async save() {},
  });
  await store.ensureLoaded('p', 'forms_camera');
  const draft = store.get('p', 'forms_camera');
  assert.equal(draft.draftText, 'resolution: 512\nyaw: 0');
  assert.equal(draft.dirty, false);
});
