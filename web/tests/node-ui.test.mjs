import { test } from 'node:test';
import assert from 'node:assert/strict';
import { isNodeEditable, NodeDraftStore } from '../src/drafts.ts';
import {
  clearNodeUiRegistry,
  getNodeUi,
  getValueUi,
  pipelineColors,
  registerNodeUi,
  registerValueUi,
  resolvePreviewBg,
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
