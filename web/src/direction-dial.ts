import {LitElement, html, svg} from 'lit';
import {customElement, property, state} from 'lit/decorators.js';
import {angleAt, arc, direction, elevationHandle, orbit, project, type Angles} from './direction';
import './direction.css';

const axes = ['azimuth', 'elevation'] as const;
const degree = (v: number) => Number(v.toFixed(2)) + '\u00b0';

@customElement('direction-dial')
export class DirectionDial extends LitElement {
  protected createRenderRoot() { return this; }
  @property({attribute:false}) angles: Angles = {azimuth:0, elevation:0};
  @property({type:Boolean, reflect:true}) editable = false;
  @property({type:Boolean, reflect:true}) compact = false;
  @state() private hint = '';
  private drag?: {axis: keyof Angles; pointer: number};

  private change(axis: keyof Angles, value: number) {
    this.hint = '';
    this.dispatchEvent(new CustomEvent('direction-change', {detail:{...this.angles, [axis]:value}}));
  }

  private start(event: PointerEvent) {
    if (!this.editable || event.button !== 0 || this.drag) return;
    const axis = (event.target as Element).closest('[data-axis]')?.getAttribute('data-axis');
    if (axis !== 'azimuth' && axis !== 'elevation') return;
    (event.currentTarget as SVGSVGElement).setPointerCapture(event.pointerId);
    this.drag = {axis, pointer:event.pointerId};
    this.move(event);
  }

  private move(event: PointerEvent) {
    if (!this.editable || this.drag?.pointer !== event.pointerId) return;
    const matrix = (event.currentTarget as SVGSVGElement).getScreenCTM();
    if (!matrix) return;
    const {x,y} = new DOMPoint(event.clientX, event.clientY).matrixTransform(matrix.inverse());
    const axis = this.drag.axis;
    const rounded = Math.round(angleAt(axis,x,y));
    this.change(axis, rounded === 360 ? 0 : rounded);
  }

  private stop(event: PointerEvent) {
    if (this.drag?.pointer === event.pointerId) this.drag = undefined;
  }

  private handle(axis: keyof Angles, p: {x:number; y:number}) {
    return svg`<g data-axis=${axis} transform="translate(${p.x} ${p.y})">
      <circle r="13" fill="transparent" vector-effect="non-scaling-stroke" stroke="transparent" stroke-width="16"/>
      <circle r="8" fill="#111921" stroke="currentColor" stroke-width="2"/>
      <circle r="4.5" fill="currentColor"/>
    </g>`;
  }

  private control(axis: keyof Angles) {
    const label = axis === 'azimuth' ? 'Azimuth' : 'Elevation';
    const min = axis === 'azimuth' ? 0 : -90;
    const max = axis === 'azimuth' ? 360 : 90;
    const value = this.angles[axis];
    const input = (event: Event) => {
      const field = event.currentTarget as HTMLInputElement;
      if (Number.isFinite(field.valueAsNumber) && field.validity.valid) {
        this.change(axis, field.valueAsNumber);
      } else {
        this.hint = `${label} must be between ${min}° and ${max}°.`;
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Enter' || e.key === 'Escape') {
        e.stopPropagation();
        if (e.key === 'Escape') (e.currentTarget as HTMLElement).blur();
      }
    };
    return html`<div class="axis-control" data-axis=${axis}>
      <span>${label}</span>
      <input type="range" aria-label=${label} min=${min} max=${max} step="0.1" style="--progress:${100*(value-min)/(max-min)}%" .value=${String(value)} @input=${input} @keydown=${onKeyDown}>
      <label><input type="number" aria-label="${label} degrees" min=${min} max=${max} step="any"
        .value=${String(value)} @input=${input} @keydown=${onKeyDown}
        @change=${(e: Event) => (e.currentTarget as HTMLInputElement).value = String(this.angles[axis])}>&deg;</label>
    </div>`;
  }

  render() {
    const {azimuth,elevation} = this.angles;
    const vector = direction(this.angles);
    const tip = project(vector);
    const flat = project({...vector,z:0});
    const az = project(direction({azimuth,elevation:0}));
    const el = elevationHandle(elevation);
    const {x,y,r,tilt} = orbit;
    const elevationPath = `M ${arc.x} ${arc.y-arc.r} a ${arc.r} ${arc.r} 0 0 0 0 ${2*arc.r}`;
    const heading = Math.atan2(tip.y-y,tip.x-x)*180/Math.PI;
    return html`<div class="direction-plot">
      <svg viewBox="0 0 304 222" role="img" aria-label="Azimuth ${degree(azimuth)}, elevation ${degree(elevation)}"
        @pointerdown=${this.start} @pointermove=${this.move} @pointerup=${this.stop}
        @pointercancel=${this.stop} @lostpointercapture=${this.stop}>
        <g fill="none" stroke="#384758" stroke-width="1">
          <path d="M${x-r} ${y}H${x+r} M${x} 24V198" stroke-dasharray="3 4"/>
          <ellipse cx=${x} cy=${y} rx=${r} ry=${r*tilt} stroke="#59786e" fill="#8ce5c509" stroke-width="2"/>
          <path d=${elevationPath} stroke="#666c89" stroke-width="2"/>
          ${Array.from({length:13},(_,i)=>{
            const p=elevationHandle(i*15-90);
            const len=i%3===0 ? 0.88 : 0.94;
            return svg`<path stroke="#868ca8" d="M${p.x} ${p.y}L${arc.x+(p.x-arc.x)*len} ${arc.y+(p.y-arc.y)*len}"/>`;
          })}
          ${Array.from({length:24},(_,i)=>{
            const p=project(direction({azimuth:i*15,elevation:0}));
            return svg`<circle cx=${p.x} cy=${p.y} r=${i%6===0?2.6:1.4} fill="#91baad" stroke="none"/>`;
          })}
          <path d="M${x} ${y}L${az.x} ${az.y}" stroke="#8ce5c5" stroke-dasharray="4 3"/>
          <path d="M${flat.x} ${flat.y}L${tip.x} ${tip.y}" stroke="#afa6f8" stroke-dasharray="3 3"/>
          <circle cx=${flat.x} cy=${flat.y} r="3" fill="#ada4ed"/>
          <path d="M${x} ${y}L${tip.x} ${tip.y}" stroke="#ffda89" stroke-width="3"/>
          <circle cx=${x} cy=${y} r="4" fill="#e0e9ee"/>
        </g>
        <g font-size="10" fill="#afbecc" text-anchor="middle">
          <text x="286" y="90">+X</text><text x="192" y="54">+Y</text><text x="192" y="16">+Z</text>
          <text x="100" y="25">+90&#176;</text><text x="100" y="202">-90&#176;</text>
          <text x="54" y="115">0&#176;</text>
        </g>
        <g transform="translate(${tip.x} ${tip.y}) rotate(${heading})">
          <circle r="13" fill="#ffc84d20"/>
          ${Math.hypot(tip.x-x,tip.y-y)>15
            ? svg`<path d="M6 0L-9 -7L-6 0L-9 7Z" fill="#ffdc8f"/>`
            : svg`<circle r="6" fill="#ffdc8f"/>`}
        </g>
        <g stroke="transparent" stroke-width="20" fill="none">
          <ellipse data-axis="azimuth" cx=${x} cy=${y} rx=${r} ry=${r*tilt}/>
          <path data-axis="elevation" d=${elevationPath}/>
        </g>
        ${this.handle('azimuth',az)}
        ${this.handle('elevation',el)}
      </svg>
    </div>
    ${this.editable && !this.compact ? html`
      <p class="dial-hint" role="status">${this.hint || 'Drag the mint handle to rotate or the violet handle to tilt.'}</p>
      ${axes.map(axis=>this.control(axis))}
      <div class="vector-readout">${['x','y','z'].map(k=>html`<span>${k.toUpperCase()} ${vector[k as keyof typeof vector].toFixed(3)}</span>`)}</div>
    ` : html`<div class="angle-values"><span data-axis="azimuth">Az ${degree(azimuth)}</span>
      <span data-axis="elevation">El ${degree(elevation)}</span></div>`}
    `;
  }
}
