import type { CardStatus } from '../src/node-ui';
import type {
  ColorSwatch,
  ContentPreview,
  ResolvedNode,
} from '../src/types';
import type { SourcePayload } from '../src/drafts';

/** Inline SVG data URIs so harness image cards load deterministically without network I/O. */
function makeSwatchSvg(bg: string, fg: string, label: string, w = 160, h = 160): string {
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}">
    <rect width="${w}" height="${h}" rx="12" fill="${bg}"/>
    <circle cx="${w / 2}" cy="${h / 2 - 8}" r="${Math.min(w, h) * 0.28}" fill="${fg}"/>
    <text x="${w / 2}" y="${h - 14}" fill="#eef2f7" font-family="sans-serif" font-size="14" text-anchor="middle">${label}</text>
  </svg>`;
  return `data:image/svg+xml;utf8,${encodeURIComponent(svg)}`;
}

export const SAMPLE_BADGE_A = makeSwatchSvg('#16212c', '#38bdf8', 'v1');
export const SAMPLE_BADGE_B = makeSwatchSvg('#1d192a', '#fbbf24', 'v2');
export const SAMPLE_GRID_IMG = makeSwatchSvg('#1b2633', '#2dd4bf', '96 / 48 / 24 px', 360, 220);

export const SAMPLE_SWATCHES: ColorSwatch[] = [
  { id: 'backdrop', label: 'Backdrop', hex: '#1e3a5f' },
  { id: 'primary', label: 'Primary', hex: '#ffd91a' },
  { id: 'muted', label: 'Inactive', hex: '#8a9096' },
  { id: 'accent', label: 'Accent', hex: '#229b9c' },
];

export type SheetId = 'cards-text' | 'cards-controls' | 'cards-status' | 'widgets';

export interface CardFixture {
  id: string;
  sheet: Exclude<SheetId, 'widgets'>;
  label: string;
  node: ResolvedNode;
  content?: ContentPreview;
  imageUrl?: string;
  source?: SourcePayload;
  dirtyEdit?: { kind: 'text' | 'yaml' | 'color'; value: string };
  status?: CardStatus;
  selected?: boolean;
  stale?: boolean;
  historical?: boolean;
  expectScroll?: boolean;
}

function makeNode(overrides: Partial<ResolvedNode> & Pick<ResolvedNode, 'id' | 'title' | 'uses'>): ResolvedNode {
  return {
    category: 'Local',
    execution_class: 'local',
    inputs: [],
    outputs: [],
    bindings: {},
    params: {},
    ...overrides,
  };
}

const LONG_PROMPT = [
  'Paint one crisp stylized icon on a transparent backdrop.',
  'Use clean silhouette edges with readable micro-contrast.',
  'Keep internal highlights warm and shadows deep teal.',
  'Avoid photorealistic noise, text overlays, or watermarks.',
  'Preserve the exact contour from image 1.',
  'Line 6: maintain tactile painted specular falloff.',
  'Line 7: keep rim light focused on top-left curvature.',
  'Line 8: ensure silhouette holds up at 24px.',
  'Line 9: avoid muddy grays in midtones.',
  'Line 10: preserve full alpha around outer edges.',
  'Line 11: consistent brush stroke scale across variants.',
  'Line 12: soft subsurface glow near core.',
].join('\n');

const LONG_YAML = Array.from({ length: 12 }, (_, i) => `param_${i + 1}: ${(i + 1) * 0.1}`).join('\n');

export const CARD_FIXTURES: CardFixture[] = [
  // --- Sheet 1: cards-text ---
  {
    id: 'text-inline',
    sheet: 'cards-text',
    label: 'Literal prompt',
    node: makeNode({
      id: 'literal',
      title: 'Inline Prompt',
      uses: 'text.value@1',
      outputs: [{ name: 'text', value_type: 'text', optional: false }],
      params: { text: 'Add rim lighting.' },
    }),
    source: { file: 'pipeline.yml', revision: 'rev-0', text: false, value: { text: 'Add rim lighting.' } },
  },
  {
    id: 'text-empty-editable',
    sheet: 'cards-text',
    label: 'Empty editable text loader',
    node: makeNode({
      id: 'extra_empty',
      title: 'Extra prompt (empty)',
      category: 'Loader',
      execution_class: 'loader',
      uses: 'core.load_text@1',
      outputs: [{ name: 'text', value_type: 'text', optional: false }],
      params: { file: 'extra.txt' },
    }),
    content: { kind: 'text', text: '' },
    source: { file: 'prompts/extra.txt', revision: 'rev-1', text: true, value: '' },
  },
  {
    id: 'text-two-lines-trailing',
    sheet: 'cards-text',
    label: '2-line text with trailing newline',
    node: makeNode({
      id: 'text_trailing',
      title: 'Two-line prompt',
      category: 'Loader',
      execution_class: 'loader',
      uses: 'core.load_text@1',
      outputs: [{ name: 'text', value_type: 'text', optional: false }],
      params: { file: 'two.txt' },
    }),
    content: { kind: 'text', text: 'First short line.\nSecond short line.\n' },
    source: {
      file: 'prompts/two.txt',
      revision: 'rev-2',
      text: true,
      value: 'First short line.\nSecond short line.\n',
    },
  },
  {
    id: 'text-short-editable',
    sheet: 'cards-text',
    label: 'Short editable text loader',
    node: makeNode({
      id: 'extra_short',
      title: 'Variant note',
      category: 'Loader',
      execution_class: 'loader',
      uses: 'core.load_text@1',
      outputs: [{ name: 'text', value_type: 'text', optional: false }],
      params: { file: 'note.txt' },
    }),
    content: { kind: 'text', text: 'Make it look energized.' },
    source: { file: 'prompts/note.txt', revision: 'rev-3', text: true, value: 'Make it look energized.' },
  },
  {
    id: 'text-long-scrollable',
    sheet: 'cards-text',
    label: 'Long scrollable text loader',
    node: makeNode({
      id: 'prompt_body',
      title: 'Stylizer Prompt',
      category: 'Loader',
      execution_class: 'loader',
      uses: 'core.load_text@1',
      outputs: [{ name: 'text', value_type: 'text', optional: false }],
      params: { file: 'paint.txt' },
    }),
    content: { kind: 'text', text: LONG_PROMPT },
    source: { file: 'prompts/paint.txt', revision: 'rev-4', text: true, value: LONG_PROMPT },
    expectScroll: true,
  },
  {
    id: 'text-empty-readonly',
    sheet: 'cards-text',
    label: 'Empty computed text',
    node: makeNode({
      id: 'fmt_empty',
      title: 'Computed (empty)',
      uses: 'text.format@1',
      inputs: [{ name: 'template', value_type: 'text', optional: false }],
      outputs: [{ name: 'text', value_type: 'text', optional: false }],
    }),
    content: { kind: 'text', text: '' },
  },
  {
    id: 'text-computed-format',
    sheet: 'cards-text',
    label: 'Computed formatted prompt',
    node: makeNode({
      id: 'fmt_full',
      title: 'Composed Prompt',
      uses: 'text.format@1',
      inputs: [
        { name: 'template', value_type: 'text', optional: false },
        { name: 'color', value_type: 'params', optional: false },
        { name: 'extra', value_type: 'text', optional: true },
      ],
      outputs: [{ name: 'text', value_type: 'text', optional: false }],
    }),
    content: { kind: 'text', text: LONG_PROMPT },
    expectScroll: true,
  },
  {
    id: 'yaml-2-lines',
    sheet: 'cards-text',
    label: '2-line YAML params',
    node: makeNode({
      id: 'camera_params',
      title: 'Camera params',
      category: 'Loader',
      execution_class: 'loader',
      uses: 'core.load_yaml@1',
      outputs: [{ name: 'params', value_type: 'params', optional: false }],
      params: { file: 'forms.yml', key: 'camera' },
    }),
    content: { kind: 'yaml', text: 'resolution: 512\nyaw: 0.0\n' },
    source: {
      file: 'forms.yml',
      revision: 'rev-5',
      text: false,
      value: { resolution: 512, yaw: 0 },
    },
  },
  {
    id: 'yaml-3-lines',
    sheet: 'cards-text',
    label: '3-line YAML params',
    node: makeNode({
      id: 'geom_params',
      title: 'Geometry params',
      category: 'Loader',
      execution_class: 'loader',
      uses: 'core.load_yaml@1',
      outputs: [{ name: 'params', value_type: 'params', optional: false }],
      params: { file: 'forms.yml', key: 'geometry' },
    }),
    content: { kind: 'yaml', text: 'radius: 0.48\nstroke: 0.34\nfullness: 1.0\n' },
    source: {
      file: 'forms.yml',
      revision: 'rev-6',
      text: false,
      value: { radius: 0.48, stroke: 0.34, fullness: 1 },
    },
  },
  {
    id: 'yaml-wrapping-lines',
    sheet: 'cards-text',
    label: 'Long wrapping YAML line',
    node: makeNode({
      id: 'wrap_params',
      title: 'Wrapping YAML',
      category: 'Loader',
      execution_class: 'loader',
      uses: 'core.load_yaml@1',
      outputs: [{ name: 'params', value_type: 'params', optional: false }],
      params: { file: 'forms.yml', key: 'notes' },
    }),
    content: {
      kind: 'yaml',
      text: 'summary: stylized emblem with bold rim lighting and deep contrast\nscale: 2\n',
    },
    source: {
      file: 'forms.yml',
      revision: 'rev-7',
      text: false,
      value: {
        summary: 'stylized emblem with bold rim lighting and deep contrast',
        scale: 2,
      },
    },
  },
  {
    id: 'yaml-12-lines',
    sheet: 'cards-text',
    label: '12-line scrollable YAML',
    node: makeNode({
      id: 'long_yaml',
      title: 'Many YAML keys',
      category: 'Loader',
      execution_class: 'loader',
      uses: 'core.load_yaml@1',
      outputs: [{ name: 'params', value_type: 'params', optional: false }],
      params: { file: 'forms.yml', key: 'many' },
    }),
    content: { kind: 'yaml', text: LONG_YAML },
    source: {
      file: 'forms.yml',
      revision: 'rev-8',
      text: false,
      value: Object.fromEntries(Array.from({ length: 12 }, (_, i) => [`param_${i + 1}`, Number(((i + 1) * 0.1).toFixed(1))])),
    },
    expectScroll: true,
  },

  // --- Sheet 2: cards-controls ---
  {
    id: 'color-swatch-valid',
    sheet: 'cards-controls',
    label: 'Bare hex YAML color loader',
    node: makeNode({
      id: 'color_primary',
      title: 'Primary color',
      category: 'Loader',
      execution_class: 'loader',
      uses: 'core.load_yaml@1',
      outputs: [{ name: 'params', value_type: 'params', optional: false }],
      params: { file: 'palette.yml', key: 'primary' },
    }),
    content: { kind: 'color', hex: '#ffd91a' },
    source: { file: 'palette.yml', revision: 'rev-9', text: false, value: '#ffd91a' },
  },
  {
    id: 'color-value-node',
    sheet: 'cards-controls',
    label: 'color.value@1 inline node',
    node: makeNode({
      id: 'color_val',
      title: 'Accent Swatch',
      uses: 'color.value@1',
      outputs: [{ name: 'color', value_type: 'params', optional: false }],
      params: { color: '#229b9c' },
    }),
    source: { file: 'pipeline.yml', revision: 'rev-10', text: false, value: { color: '#229b9c' } },
  },
  {
    id: 'color-swatch-dirty-invalid',
    sheet: 'cards-controls',
    label: 'Invalid hex draft',
    node: makeNode({
      id: 'color_bad',
      title: 'Invalid Hex Draft',
      category: 'Loader',
      execution_class: 'loader',
      uses: 'core.load_yaml@1',
      outputs: [{ name: 'params', value_type: 'params', optional: false }],
      params: { file: 'palette.yml', key: 'bad' },
    }),
    content: { kind: 'color', hex: '#38bdf8' },
    source: { file: 'palette.yml', revision: 'rev-11', text: false, value: '#38bdf8' },
    dirtyEdit: { kind: 'color', value: '#zzzz' },
  },
  {
    id: 'direction-3d',
    sheet: 'cards-controls',
    label: 'math.direction3@1 orbital dial',
    node: makeNode({
      id: 'light_dir',
      title: 'Light Angle',
      uses: 'math.direction3@1',
      outputs: [{ name: 'direction', value_type: 'params', optional: false }],
      params: { azimuth: 132, elevation: 42 },
    }),
    source: {
      file: 'pipeline.yml',
      revision: 'rev-12',
      text: false,
      value: { azimuth: 132, elevation: 42 },
    },
  },
  {
    id: 'scalar-bounded',
    sheet: 'cards-controls',
    label: 'math.scalar@1 bounded slider',
    node: makeNode({
      id: 'scalar_a',
      title: 'Glow Radius',
      uses: 'math.scalar@1',
      outputs: [{ name: 'value', value_type: 'scalar', optional: false }],
      params: { value: 6.5, min: 0, max: 12, step: 0.5, unit: 'px' },
    }),
    source: {
      file: 'pipeline.yml',
      revision: 'rev-13',
      text: false,
      value: { value: 6.5, min: 0, max: 12, step: 0.5, unit: 'px' },
    },
  },
  {
    id: 'scalar-unbounded',
    sheet: 'cards-controls',
    label: 'math.scalar@1 numeric only',
    node: makeNode({
      id: 'scalar_b',
      title: 'Seed Offset',
      uses: 'math.scalar@1',
      outputs: [{ name: 'value', value_type: 'scalar', optional: false }],
      params: { value: 42 },
    }),
    source: { file: 'pipeline.yml', revision: 'rev-14', text: false, value: { value: 42 } },
  },
  {
    id: 'asset-binary',
    sheet: 'cards-controls',
    label: 'Binary asset loader card',
    node: makeNode({
      id: 'mesh_asset',
      title: 'Hero Mesh',
      category: 'Loader',
      execution_class: 'loader',
      uses: 'core.load_bytes@1',
      outputs: [{ name: 'asset', value_type: 'asset', optional: false }],
      params: { file: 'hero.glb', media_type: 'model/gltf-binary' },
    }),
    content: { kind: 'asset', media_type: 'model/gltf-binary', extension: 'glb', bytes: 14580 },
  },
  {
    id: 'image-loader',
    sheet: 'cards-controls',
    label: 'Image loader card',
    node: makeNode({
      id: 'ref_img',
      title: 'Style Reference',
      category: 'Loader',
      execution_class: 'loader',
      uses: 'core.load_png@1',
      outputs: [{ name: 'rgba', value_type: 'image', optional: false }],
      params: { file: 'ref.png' },
    }),
    imageUrl: SAMPLE_BADGE_A,
  },
  {
    id: 'image-grid-wide',
    sheet: 'cards-controls',
    label: 'Wide image.grid@1 contact sheet',
    node: makeNode({
      id: 'study_grid',
      title: 'Scale Study (96 / 48 / 24 px)',
      uses: 'image.grid@1',
      inputs: [
        { name: 'images', value_type: { list: 'image' }, optional: false },
        { name: 'background', value_type: 'params', optional: true },
      ],
      outputs: [{ name: 'rgba', value_type: 'image', optional: false }],
    }),
    imageUrl: SAMPLE_GRID_IMG,
  },

  // --- Sheet 3: cards-status ---
  {
    id: 'provider-idle',
    sheet: 'cards-status',
    label: 'Provider succeeded',
    node: makeNode({
      id: 'paint_ok',
      title: 'Paint Badge',
      category: 'Provider',
      execution_class: 'provider',
      uses: 'google.generate_image@1',
      inputs: [
        { name: 'prompt', value_type: 'text', optional: false },
        { name: 'images', value_type: { list: 'image' }, optional: false },
      ],
      outputs: [{ name: 'rgba', value_type: 'image', optional: false }],
      params: { model: 'mock-ok' },
    }),
    imageUrl: SAMPLE_BADGE_A,
    status: 'succeeded',
  },
  {
    id: 'provider-stale',
    sheet: 'cards-status',
    label: 'Stale provider render',
    node: makeNode({
      id: 'paint_stale',
      title: 'Paint Badge',
      category: 'Provider',
      execution_class: 'provider',
      uses: 'google.generate_image@1',
      inputs: [
        { name: 'prompt', value_type: 'text', optional: false },
        { name: 'images', value_type: { list: 'image' }, optional: false },
      ],
      outputs: [{ name: 'rgba', value_type: 'image', optional: false }],
      params: { model: 'mock-ok' },
    }),
    imageUrl: SAMPLE_BADGE_B,
    status: 'succeeded',
    stale: true,
  },
  {
    id: 'provider-running',
    sheet: 'cards-status',
    label: 'Running',
    node: makeNode({
      id: 'paint_run',
      title: 'Paint Badge',
      category: 'Provider',
      execution_class: 'provider',
      uses: 'openai.generate_image@1',
      inputs: [{ name: 'prompt', value_type: 'text', optional: false }],
      outputs: [{ name: 'rgba', value_type: 'image', optional: false }],
      params: { model: 'gpt-image-2.6-sunburst' },
    }),
    imageUrl: SAMPLE_BADGE_A,
    status: 'running',
  },
  {
    id: 'provider-unknown',
    sheet: 'cards-status',
    label: 'Unknown outcome, selected',
    node: makeNode({
      id: 'paint_drop',
      title: 'Paint Badge',
      category: 'Provider',
      execution_class: 'provider',
      uses: 'google.generate_image@1',
      inputs: [{ name: 'prompt', value_type: 'text', optional: false }],
      outputs: [{ name: 'rgba', value_type: 'image', optional: false }],
      params: { model: 'gemini-3-pro-image-preview' },
    }),
    selected: true,
    status: 'unknown',
  },
  {
    id: 'provider-failed',
    sheet: 'cards-status',
    label: 'Failed state with error text',
    node: makeNode({
      id: 'val_fail',
      title: 'Validate Coverage',
      uses: 'image.validate@1',
      inputs: [{ name: 'image', value_type: 'image', optional: false }],
      outputs: [{ name: 'rgba', value_type: 'image', optional: false }],
    }),
    content: { kind: 'error', text: 'Alpha coverage 0.01 below min_alpha_coverage 0.05' },
    status: 'failed',
  },
  {
    id: 'provider-blocked',
    sheet: 'cards-status',
    label: 'Blocked by an input',
    node: makeNode({
      id: 'paint_blocked',
      title: 'Custom Generator',
      category: 'Provider',
      execution_class: 'provider',
      uses: 'studio.render@1',
      inputs: [{ name: 'prompt', value_type: 'text', optional: false }],
      outputs: [{ name: 'rgba', value_type: 'image', optional: false }],
      params: { model: 'illustration-high-resolution-preview' },
    }),
    status: 'blocked',
  },
  {
    id: 'node-selected',
    sheet: 'cards-status',
    label: 'Selected outline',
    node: makeNode({
      id: 'sel_card',
      title: 'Selected Resize',
      uses: 'image.resize@1',
      inputs: [{ name: 'image', value_type: 'image', optional: false }],
      outputs: [{ name: 'rgba', value_type: 'image', optional: false }],
    }),
    imageUrl: SAMPLE_BADGE_B,
    selected: true,
    status: 'succeeded',
  },
  {
    id: 'node-hidden-revealed',
    sheet: 'cards-status',
    label: 'Hidden node revealed (dashed)',
    node: makeNode({
      id: 'hid_card',
      title: 'Alpha Bleed (hidden)',
      hidden: true,
      uses: 'image.alpha_bleed@1',
      inputs: [{ name: 'image', value_type: 'image', optional: false }],
      outputs: [{ name: 'rgba', value_type: 'image', optional: false }],
    }),
    status: 'succeeded',
  },
  {
    id: 'node-dirty-clean-save',
    sheet: 'cards-status',
    label: 'Unsaved text draft',
    node: makeNode({
      id: 'dirty_text',
      title: 'Unsaved Prompt Draft',
      category: 'Loader',
      execution_class: 'loader',
      uses: 'core.load_text@1',
      outputs: [{ name: 'text', value_type: 'text', optional: false }],
      params: { file: 'draft.txt' },
    }),
    content: { kind: 'text', text: 'Original prompt text.' },
    source: { file: 'prompts/draft.txt', revision: 'rev-15', text: true, value: 'Original prompt text.' },
    dirtyEdit: { kind: 'text', value: 'Edited prompt text ready to commit.' },
  },
];
