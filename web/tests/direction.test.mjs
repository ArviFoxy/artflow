import {test} from 'node:test';
import assert from 'node:assert/strict';
import {direction, project, elevationHandle, angleAt} from '../src/direction.ts';

test('The two handles invert the tilted orbit and elevation arc in degrees', () => {
  for (let azimuth=0; azimuth<360; azimuth+=3) {
    const {x,y} = project(direction({azimuth,elevation:0}));
    assert.ok(Math.abs(angleAt('azimuth',x,y)-azimuth)<1e-9);
  }
  for (let elevation=-90; elevation<=90; elevation++) {
    const {x,y} = elevationHandle(elevation);
    assert.ok(Math.abs(angleAt('elevation',x,y)-elevation)<1e-9);
  }
});

test('The direction is unit length and angles use the shader coordinate system', () => {
  const v=direction({azimuth:132,elevation:42});
  assert.ok(v.x<0 && v.y>0 && v.z>0);
  assert.ok(Math.abs(Math.hypot(v.x,v.y,v.z)-1)<1e-12);
  assert.ok(Math.abs(direction({azimuth:90,elevation:0}).y-1)<1e-12);
  assert.equal(direction({azimuth:0,elevation:-90}).z,-1);
});
