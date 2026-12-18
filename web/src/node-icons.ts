import { html, svg } from 'lit';
import { fileKind, nodeKind, nodeProvider, providerBrand } from './node-ui';
import type { ResolvedNode } from './types';

function mark(label: string, shape: unknown) {
  return html`<svg class="kind-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor"
    stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" role="img" aria-label=${label}>
    <title>${label}</title>${shape}
  </svg>`;
}

const spark = svg`<path fill="currentColor" stroke="none"
  d="M12 1C13.6 8 16 10.4 23 12C16 13.6 13.6 16 12 23C10.4 16 8 13.6 1 12C8 10.4 10.4 8 12 1Z"/>`;

export function providerIcon(provider: string) {
  const brand = providerBrand(provider);
  const label = `${brand?.name ?? provider} AI generator`;
  if (brand) {
    return html`<img class="kind-icon" src=${brand.logo} alt=${label} title=${brand.name} draggable="false">`;
  }
  return mark(label, svg`<g transform="translate(0 4) scale(.8)">${spark}</g>
    <path d="M18.5 2v7M15 5.5h7"/>`);
}

export function nodeIcon(node: ResolvedNode) {
  switch (nodeKind(node)) {
    case 'provider': return providerIcon(nodeProvider(node));
    case 'loader': return mark(`${fileKind(node)} file`, svg`
      <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8ZM14 2v6h6"/>
      <path d="M8 13h8M8 17h5"/>`);
    case 'inline': return mark('Inline value', svg`
      <path d="M3 7h3m5 0h10M3 17h10m5 0h3"/>
      <circle cx="8.5" cy="7" r="2.5"/><circle cx="15.5" cy="17" r="2.5"/>`);
    case 'transform': return mark('Computed transform', svg`
      <path d="M14 4c-3-1.5-5 .2-5.6 3L6 18c-.5 2.2-1.9 3-4 2m2-10h8m2 1 6 8m-8 0 10-8"/>`);
  }
}
