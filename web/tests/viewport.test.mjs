import {test} from 'node:test';
import assert from 'node:assert/strict';
import {GraphViewport} from '../src/viewport.ts';

function setup(t) {
  const frames = new Map();
  let nextId = 1;
  const globals = {
    requestAnimationFrame(fn) { frames.set(nextId, fn); return nextId++; },
    cancelAnimationFrame(id) { frames.delete(id); },
    ResizeObserver: class { observe() {} disconnect() {} },
  };
  for (const [name, value] of Object.entries(globals)) {
    const previous = Object.getOwnPropertyDescriptor(globalThis, name);
    globalThis[name] = value;
    t.after(() => {
      if (previous) Object.defineProperty(globalThis, name, previous);
      else delete globalThis[name];
    });
  }
  const stage = {style:{}};
  const level = {textContent:''};
  const wrap = {
    clientWidth: 548, clientHeight: 348,
    querySelector: selector => selector === '.canvas-stage' ? stage : level,
    getBoundingClientRect: () => ({left:10, top:55}),
    classList: {add(){}, remove(){}},
    setPointerCapture() {},
  };
  function flush() {
    assert.equal(frames.size, 1);
    const [fn] = frames.values();
    frames.clear();
    fn();
  }
  const view = new GraphViewport();
  view.connect(wrap);
  view.setGraph({width:1000, height:600}, true);
  flush();
  assert.equal(level.textContent, '50%');
  return {view, frames, flush, stage, level};
}

const pointer = (x, y) => ({
  clientX:x, clientY:y, pointerId:1, isPrimary:true, button:0, target:{closest:()=>null},
});

test('Panning commits the last position once per frame and a returning drag is not a click', t => {
  const {view, flush, stage, frames} = setup(t);
  const start = pointer(8, 10);
  view.pointerDown(start);
  for (let x=9; x<=88; x++) view.pointerMove(pointer(x, 32));
  flush();
  assert.equal(stage.style.transform, 'translate(104px, 46px) scale(0.5)');
  assert.equal(view.pointerUp(start), false);
  flush();
  assert.equal(stage.style.transform, 'translate(24px, 24px) scale(0.5)');
  view.pointerDown(start);
  assert.equal(view.pointerUp(pointer(9, 11)), true);
  assert.equal(frames.size, 0);
});

test('Wheel deltas accumulate around the cursor, including at the zoom limit', t => {
  const {view, flush, stage, level, frames} = setup(t);
  const wheel = {clientX:134, clientY:129, deltaY:-200, preventDefault(){}};
  for (let i=0; i<10; i++) view.wheel(wheel);
  flush();
  assert.equal(level.textContent,'250%');
  // The point (200, 100) in graph coordinates stays at (124, 74) in the viewport.
  const [x,y,scale] = stage.style.transform.match(/[-\d.]+/g).map(Number);
  assert.ok(Math.abs(x + 200*scale - 124) < 1e-8);
  assert.ok(Math.abs(y + 100*scale - 74) < 1e-8);
  view.fit();
  flush();
  assert.equal(level.textContent, '50%');
  view.zoomCenter();
  view.disconnect();
  assert.equal(frames.size, 0);
});

const touch = (id, x, y, onCard = false) => ({
  clientX: x,
  clientY: y,
  pointerId: id,
  pointerType: 'touch',
  isPrimary: id === 1,
  button: 0,
  target: {
    closest: (sel) => (onCard && sel.includes('.node-card') ? {} : null),
  },
});

test('Touch drag starting on a card pans the graph without triggering deselection', t => {
  const {view, flush, stage, frames} = setup(t);
  view.pointerDown(touch(1, 100, 100, true));
  view.pointerMove(touch(1, 160, 140, true));
  flush();
  assert.equal(stage.style.transform, 'translate(84px, 64px) scale(0.5)');
  assert.equal(view.pointerUp(touch(1, 160, 140, true)), false);
  // Short tap on a card does not pan and does not signal background deselection.
  view.pointerDown(touch(2, 100, 100, true));
  assert.equal(view.pointerUp(touch(2, 102, 101, true)), false);
  assert.equal(frames.size, 0);
});

test('Two-finger touch pinch zooms the graph around the midpoint', t => {
  const {view, flush, stage, level} = setup(t);
  view.pointerDown(touch(1, 100, 155, true));
  view.pointerDown(touch(2, 200, 155, true));
  // Double the finger separation from 100px to 200px keeping midpoint at (150, 155).
  view.pointerMove(touch(1, 50, 155, true));
  view.pointerMove(touch(2, 250, 155, true));
  flush();
  assert.equal(level.textContent, '100%');
  const [, , scale] = stage.style.transform.match(/[-\d.]+/g).map(Number);
  assert.ok(Math.abs(scale - 1.0) < 1e-6);
  assert.equal(view.pointerUp(touch(1, 50, 155, true)), false);
  assert.equal(view.pointerUp(touch(2, 250, 155, true)), false);
});

test('overview can fit a very large graph below the manual zoom floor', t => {
  const {view, flush, stage, level} = setup(t);
  view.setGraph({width: 5000, height: 3000}, true);
  flush();
  assert.equal(level.textContent, '10%');
  assert.equal(stage.style.transform, 'translate(24px, 24px) scale(0.1)');
  view.zoomCenter(1.2);
  flush();
  assert.equal(level.textContent, '12%');
});
