import type { Page } from '@playwright/test';

export interface Point {
  x: number;
  y: number;
}

/** Dispatches a real touch tap via CDP Input.dispatchTouchEvent (Chromium). */
export async function touchTap(page: Page, pt: Point) {
  const cdp = await page.context().newCDPSession(page);
  try {
    await cdp.send('Input.dispatchTouchEvent', {
      type: 'touchStart',
      touchPoints: [{ x: pt.x, y: pt.y, id: 1 }],
    });
    await cdp.send('Input.dispatchTouchEvent', {
      type: 'touchEnd',
      touchPoints: [],
    });
  } finally {
    await cdp.detach();
  }
}

/** Dispatches a real single-finger touch drag via CDP Input.dispatchTouchEvent. */
export async function touchDrag(page: Page, from: Point, to: Point, steps = 10) {
  const cdp = await page.context().newCDPSession(page);
  try {
    await cdp.send('Input.dispatchTouchEvent', {
      type: 'touchStart',
      touchPoints: [{ x: from.x, y: from.y, id: 1 }],
    });
    for (let i = 1; i <= steps; i++) {
      const t = i / steps;
      await cdp.send('Input.dispatchTouchEvent', {
        type: 'touchMove',
        touchPoints: [
          {
            x: from.x + (to.x - from.x) * t,
            y: from.y + (to.y - from.y) * t,
            id: 1,
          },
        ],
      });
    }
    await cdp.send('Input.dispatchTouchEvent', {
      type: 'touchEnd',
      touchPoints: [],
    });
  } finally {
    await cdp.detach();
  }
}

/** Dispatches a real two-finger pinch gesture around `center` via CDP Input.dispatchTouchEvent. */
export async function touchPinch(
  page: Page,
  center: Point,
  startHalfDist: number,
  endHalfDist: number,
  steps = 10
) {
  const cdp = await page.context().newCDPSession(page);
  try {
    await cdp.send('Input.dispatchTouchEvent', {
      type: 'touchStart',
      touchPoints: [
        { x: center.x - startHalfDist, y: center.y, id: 1 },
        { x: center.x + startHalfDist, y: center.y, id: 2 },
      ],
    });
    for (let i = 1; i <= steps; i++) {
      const t = i / steps;
      const d = startHalfDist + (endHalfDist - startHalfDist) * t;
      await cdp.send('Input.dispatchTouchEvent', {
        type: 'touchMove',
        touchPoints: [
          { x: center.x - d, y: center.y, id: 1 },
          { x: center.x + d, y: center.y, id: 2 },
        ],
      });
    }
    await cdp.send('Input.dispatchTouchEvent', {
      type: 'touchEnd',
      touchPoints: [],
    });
  } finally {
    await cdp.detach();
  }
}
