# Artflow Standard Node & Manifest Reference

Exact `uses:` IDs, sockets, and `with:` parameter allowlists verified against
`src/nodes/` and `src/provider/`.

## Minimal `artflow.yml`

```yaml
format: 1
project_id: my-art
default_target: demo:sheet
source_roots:
  - .
owned_dirs: []
pipelines:
  demo: demo/pipeline.yml
exports: {}
```

## Minimal `<name>/pipeline.yml`

```yaml
format: 1
id: demo
groups:
  palette:
    title: "Palette"
    color: "#60a5fa"
    order: 0
nodes:
  bg:
    title: "Backdrop"
    group: palette
    uses: core.load_yaml@1
    with: { file: palette.yml, key: backdrop }
  base:
    title: "Source"
    uses: core.load_png@1
    with: { file: source.png }
  sheet:
    title: "Scale Study"
    uses: image.grid@1
    in:
      background: bg.params
      images: [base.rgba]
    with:
      widths: [96, 48, 24]
      filter: lanczos3
targets:
  sheet: sheet.rgba
```

Top-level node fields: `uses`, `title`, `group`, `hidden`, `preview_only`,
`ui`, `in`, `with`.

## Standard nodes

### Loaders (`CoreLoaderPack`)

| `uses` | Outputs | `with` params |
| --- | --- | --- |
| `core.load_png@1` | `rgba` (`image`) | `file` |
| `core.load_text@1` | `text` (`text`) | `file` |
| `core.load_yaml@1` | `params` (`params`) | `file`, `key` *(optional top-level key for sibling isolation)* |
| `core.load_bytes@1` | `asset` (`asset`) | `file` or `files`, `media_type`, `extension` |

### Text & Params (`TextPack`, `ParamsPack`)

| `uses` | Inputs | Outputs | `with` params |
| --- | --- | --- | --- |
| `text.value@1` | — | `text` (`text`) | `text` |
| `text.concat@1` | `parts` (`list<text>`) | `text` (`text`) | `separator` |
| `text.format@1` | `template` (`text`), plus dynamic named inputs (`text`/`params`/`scalar`) | `text` (`text`) | `optional` *(list of input names that may be blank/unconnected)* |
| `params.merge@1` | `items` (`list<params>`) | `params` (`params`) | *(none)* |
| `params.pick@1` | `params` (`params`) | `params` (`params`) | `key` |

### Color & Math (`ColorPack`, `MathPack`)

| `uses` | Inputs | Outputs | `with` params |
| --- | --- | --- | --- |
| `color.value@1` | — | `color` (`params`) | `color` *(hex string)* |
| `color.mix@1` | `a` (`params`), `b?` (`params`) | `color` (`params`) | `factor`, `lightness_delta`, `chroma_scale`, `hue_shift` |
| `math.direction3@1` | — | `direction` (`params`) | `azimuth`, `elevation` |
| `math.scalar@1` | — | `value` (`scalar`) | `value`, `min`, `max`, `step`, `unit` |

### Image (`ImagePack`)

| `uses` | Inputs | Outputs | `with` params |
| --- | --- | --- | --- |
| `image.resize@1` | `image` (`image`) | `rgba` (`image`) | `width`, `height`, `filter` |
| `image.grid@1` | `images` (`list<image>`), `background?` (`params`) | `rgba` (`image`) | `cols`, `row_labels`, `col_labels`, `corner_label`, `header_title`, `widths`, `filter`, `background`, `padding`, `cell_width`, `cell_height`, `text_color`, `sub_color`, `divider_color` |
| `image.diff@1` | `a` (`image`), `b` (`image`) | `sheet` (`image`) | *(none)* |
| `image.trim_pad@1` | `image` (`image`) | `rgba` (`image`) | `alpha_threshold`, `margin`, `width`, `height`, `fit`, `anchor` |
| `image.composite@1` | `background` (`image`), `foreground` (`image`), `mask?` (`image`) | `rgba` (`image`) | `blend`, `offset_x`, `offset_y`, `opacity` |
| `image.alpha_bleed@1` | `image` (`image`) | `rgba` (`image`) | `iterations`, `alpha_threshold` |
| `image.validate@1` | `image` (`image`) | `rgba` (`image`) | `width`, `height`, `min_width`, `min_height`, `min_margin`, `min_alpha_coverage`, `max_alpha_coverage`, `fail_on_error` |
| `image.color_adjust@1` | `image` (`image`), `tint?` (`params`) | `rgba` (`image`) | `hue_shift`, `saturation`, `lightness`, `contrast`, `tint`, `tint_strength`, `opacity` |
| `image.channel_pack@1` | `r?`, `g?`, `b?`, `a?` (`image`) | `rgba` (`image`) | `width`, `height`, `r_source`, `g_source`, `b_source`, `a_source`, `r_fill`, `g_fill`, `b_fill`, `a_fill`, `r_invert`, `g_invert`, `b_invert`, `a_invert` |

### Paid Providers (`StandardProviderPack`)

| `uses` | Secret | Inputs | Outputs | `with` params |
| --- | --- | --- | --- | --- |
| `google.generate_image@1` | `google` | `prompt` (`text`), `images` (`list<image>`) | `rgba` (`image`) | `model`, `size`, `aspect_ratio`, `background`, `seed` |
| `openai.generate_image@1` | `openai` | `prompt` (`text`), `images?` (`list<image>`) | `rgba` (`image`) | `model`, `size`, `quality`, `background` |
