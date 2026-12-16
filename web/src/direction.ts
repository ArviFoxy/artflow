export interface Angles { azimuth: number; elevation: number }

const rad = Math.PI / 180;
export const orbit = {x: 192, y: 111, r: 96, tilt: 0.47};
export const arc = {x: 97, y: 111, r: 76};
const vertical = Math.sqrt(1 - orbit.tilt ** 2);

export function direction({azimuth, elevation}: Angles) {
  const a = azimuth * rad;
  const e = elevation * rad;
  const radius = Math.abs(elevation) === 90 ? 0 : Math.cos(e);
  return {x: Math.cos(a) * radius, y: Math.sin(a) * radius, z: Math.sin(e)};
}

// Orthographic view tilted above XY. Screen Y increases downwards.
export function project({x, y, z}: ReturnType<typeof direction>) {
  return {
    x: orbit.x + orbit.r * x,
    y: orbit.y - orbit.r * (orbit.tilt * y + vertical * z),
  };
}

export function elevationHandle(degrees: number) {
  return {x: arc.x - arc.r * Math.cos(degrees * rad), y: arc.y - arc.r * Math.sin(degrees * rad)};
}

export function angleAt(axis: keyof Angles, x: number, y: number) {
  if (axis === 'azimuth') {
    const a = Math.atan2((orbit.y - y) / orbit.tilt, x - orbit.x) / rad;
    return (a + 360) % 360;
  }
  return Math.atan2(arc.y - y, Math.max(0, arc.x - x)) / rad;
}
