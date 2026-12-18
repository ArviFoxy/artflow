import { mkdirSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { expect, type Page } from '@playwright/test';
import { socketYOffset } from '../../src/layout.ts';

export const SHEETS_DIR = resolve(import.meta.dirname, '../../test-results/sheets');

export async function saveSheet(page: Page, name: string, fullPage = true): Promise<string> {
  mkdirSync(SHEETS_DIR, { recursive: true });
  const filePath = resolve(SHEETS_DIR, `${name}.png`);
  mkdirSync(dirname(filePath), { recursive: true });
  await page.screenshot({ path: filePath, fullPage, animations: 'disabled' });
  return filePath;
}

export interface ErrorCollector {
  assertNoErrors(): void;
  consoleErrors: string[];
  pageErrors: string[];
  httpErrors: string[];
}

export function attachErrorCollector(
  page: Page,
  options: { allowHttpStatus?: (url: string, status: number) => boolean } = {}
): ErrorCollector {
  const consoleErrors: string[] = [];
  const pageErrors: string[] = [];
  const httpErrors: string[] = [];

  page.on('console', (msg) => {
    if (msg.type() === 'error') consoleErrors.push(msg.text());
  });
  page.on('pageerror', (err) => {
    pageErrors.push(String(err));
  });
  page.on('response', (res) => {
    const status = res.status();
    if (status >= 400 && !options.allowHttpStatus?.(res.url(), status)) {
      httpErrors.push(`${status} ${res.url()}`);
    }
  });

  return {
    consoleErrors,
    pageErrors,
    httpErrors,
    assertNoErrors() {
      expect(
        { consoleErrors, pageErrors, httpErrors },
        'Expected zero browser console, page, or HTTP errors'
      ).toEqual({
        consoleErrors: [],
        pageErrors: [],
        httpErrors: [],
      });
    },
  };
}

export interface InvariantOptions {
  /** Check pairwise card overlaps (true for full-graph canvases; false for isolated harness tiles). */
  checkOverlaps?: boolean;
  /** Check that grouped cards sit inside their `.group-frame` below `.group-label`. */
  checkGroups?: boolean;
  /** Check textarea clipping on short editable text and <=10-line YAML cards. */
  checkClipping?: boolean;
}

/**
 * Checks structural layout invariants in unscaled stage coordinates across every visible `.node-card`:
 *  - No descendant overflows its card box (except socket dots).
 *  - No unintended textarea clipping on short editable text or <=10-line YAML cards.
 *  - Every `.sock-dot` aligns with ELK's `socketYOffset(idx)`.
 *  - Optionally: zero pairwise card overlaps and full group-frame containment.
 */
export async function assertUiInvariants(page: Page, opts: InvariantOptions = {}) {
  const checkOverlaps = opts.checkOverlaps ?? false;
  const checkGroups = opts.checkGroups ?? false;
  const checkClipping = opts.checkClipping ?? true;
  const baseSocketY = socketYOffset(0);
  const socketStep = socketYOffset(1) - socketYOffset(0);

  const violations = await page.evaluate(
    ({ checkOverlaps, checkGroups, checkClipping, baseSocketY, socketStep }) => {
      const problems: string[] = [];
      const stage = document.querySelector<HTMLElement>('.canvas-stage');
      const scaleMatch = stage?.style.transform.match(/scale\(([^)]+)\)/);
      const scale = scaleMatch ? parseFloat(scaleMatch[1]) : 1;

      const cards = [...document.querySelectorAll<HTMLElement>('.node-card')].filter((c) => {
        const r = c.getBoundingClientRect();
        return r.width > 0 && r.height > 0 && getComputedStyle(c).visibility !== 'hidden';
      });

      if (cards.length === 0) {
        problems.push('No visible .node-card elements found');
        return problems;
      }

      const cardBoxes: Array<{
        id: string;
        group: string | null;
        left: number;
        top: number;
        right: number;
        bottom: number;
      }> = [];

      for (const card of cards) {
        const id = card.getAttribute('data-node') ?? '(unknown)';
        const r = card.getBoundingClientRect();
        let visLeft = r.left;
        let visTop = r.top;
        let visRight = r.right;
        let visBottom = r.bottom;

        // 1. Descendant bounding-box overflow check.
        for (const el of card.querySelectorAll<HTMLElement>('*')) {
          if (el.classList.contains('sock-dot')) continue;
          if (el.matches('.model-row, .model-name, .kind-label, .node-title') &&
              (el.scrollWidth > el.clientWidth + 1 || el.scrollHeight > el.clientHeight + 1)) {
            problems.push(`Card "${id}" clips ${el.className}`);
          }
          const cr = el.getBoundingClientRect();
          if (cr.width === 0 && cr.height === 0) continue;
          const overTop = (r.top - cr.top) / scale;
          const overLeft = (r.left - cr.left) / scale;
          const overBottom = (cr.bottom - r.bottom) / scale;
          const overRight = (cr.right - r.right) / scale;
          if (overBottom > 1.5 || overRight > 1.5 || overTop > 1.5 || overLeft > 1.5) {
            problems.push(
              `Card "${id}" descendant <${el.tagName.toLowerCase()}.${el.className}> overflows ` +
                `(top=${overTop.toFixed(1)}, right=${overRight.toFixed(1)}, bottom=${overBottom.toFixed(1)}, left=${overLeft.toFixed(1)} stage px)`
            );
          }
          if (cr.left < visLeft) visLeft = cr.left;
          if (cr.top < visTop) visTop = cr.top;
          if (cr.right > visRight) visRight = cr.right;
          if (cr.bottom > visBottom) visBottom = cr.bottom;
        }

        cardBoxes.push({
          id,
          group: card.getAttribute('data-group'),
          left: visLeft,
          top: visTop,
          right: visRight,
          bottom: visBottom,
        });

        // 2. Socket Y alignment against ELK socketYOffset(idx).
        for (const col of card.querySelectorAll<HTMLElement>('.sock-col')) {
          const isRight = col.classList.contains('right');
          const dots = [...col.querySelectorAll<HTMLElement>('.sock-dot')];
          dots.forEach((dot, idx) => {
            const dr = dot.getBoundingClientRect();
            const edge = isRight ? r.right : r.left;
            const offsetX = (dr.left + dr.width / 2 - edge) / scale;
            if (Math.abs(offsetX) > 1) {
              problems.push(`Card "${id}" socket[${idx}] drifted ${offsetX.toFixed(1)}px from its edge`);
            }
            const dotCenterY = (dr.top + dr.height / 2 - r.top) / scale;
            const expectedY = baseSocketY + idx * socketStep;
            if (Math.abs(dotCenterY - expectedY) > 1.8) {
              problems.push(
                `Card "${id}" ${isRight ? 'output' : 'input'} socket[${idx}] centerY=${dotCenterY.toFixed(1)} != expected ${expectedY}`
              );
            }
          });
        }

        // 3. Unintended textarea clipping on short editable text and <=10-line YAML cards.
        if (checkClipping) {
          const tile = card.closest<HTMLElement>('[data-expect-scroll]');
          const expectScroll = tile?.getAttribute('data-expect-scroll') === 'true';
          const ta = card.querySelector<HTMLTextAreaElement>(
            'textarea.card-inline-text, textarea.card-inline-yaml'
          );
          if (ta && !expectScroll) {
            const isYaml = ta.classList.contains('card-inline-yaml');
            const norm = ta.value.replace(/\r\n/g, '\n');
            const wrappedLines = norm.split('\n').reduce((sum, line) => {
              return sum + Math.max(1, Math.ceil(line.length / (isYaml ? 22 : 32)));
            }, 0);
            const shouldFit = isYaml ? wrappedLines <= 10 : wrappedLines <= 3;
            if (shouldFit && ta.scrollHeight > ta.clientHeight + 2) {
              problems.push(
                `Card "${id}" textarea.${ta.className} clips content ` +
                  `(scrollHeight=${ta.scrollHeight} > clientHeight=${ta.clientHeight}, lines=${wrappedLines})`
              );
            }
          }
        }
      }

      // 4. Pairwise card overlap check in stage units.
      if (checkOverlaps) {
        const tol = 1.0 * scale;
        for (let i = 0; i < cardBoxes.length; i++) {
          const a = cardBoxes[i];
          for (let j = i + 1; j < cardBoxes.length; j++) {
            const b = cardBoxes[j];
            if (
              a.left < b.right - tol &&
              a.right > b.left + tol &&
              a.top < b.bottom - tol &&
              a.bottom > b.top + tol
            ) {
              problems.push(`Cards "${a.id}" and "${b.id}" overlap visually`);
            }
          }
        }
      }

      // 5. Group-frame containment check.
      if (checkGroups) {
        const frames = new Map<string, { rect: DOMRect; labelBottom: number }>();
        for (const frame of document.querySelectorAll<HTMLElement>('.group-frame[data-group]')) {
          const gid = frame.getAttribute('data-group')!;
          const label = frame.querySelector<HTMLElement>('.group-label');
          const fr = frame.getBoundingClientRect();
          const lb = label ? label.getBoundingClientRect().bottom : fr.top;
          frames.set(gid, { rect: fr, labelBottom: lb });
        }
        for (const box of cardBoxes) {
          if (!box.group) continue;
          const frame = frames.get(box.group);
          if (!frame) continue;
          const pad = 2 * scale;
          if (
            box.left < frame.rect.left - pad ||
            box.right > frame.rect.right + pad ||
            box.top < frame.labelBottom - pad ||
            box.bottom > frame.rect.bottom + pad
          ) {
            problems.push(`Card "${box.id}" escapes its group frame "${box.group}"`);
          }
        }
      }

      return problems;
    },
    { checkOverlaps, checkGroups, checkClipping, baseSocketY, socketStep }
  );

  expect(violations, `UI geometry invariant violations:\n${violations.join('\n')}`).toEqual([]);
}
