import { LitElement, html, nothing } from 'lit';
import { customElement, property, state } from 'lit/decorators.js';
import Color from 'colorjs.io';
import iro from '@jaames/iro';

const hex = (color: Color) => color.to('srgb').toGamut({method:'oklch.c'}).toString({format:'hex',collapse:false});
const spaces = {
  oklch: [['Lightness',1,0.001],['Chroma',0.4,0.001],['Hue',360,1]],
  hsl: [['Hue',360,1],['Saturation',100,1],['Lightness',100,1]],
  srgb: [['Red',255,1],['Green',255,1],['Blue',255,1]],
} as const;
type Space = keyof typeof spaces;
type Picker = {open:()=>Promise<{sRGBHex:string}>};
const Dropper = (window as Window & {EyeDropper?:new()=>Picker}).EyeDropper;

@customElement('color-studio')
export class ColorStudio extends LitElement {
  protected createRenderRoot(){ return this; }
  @property() initial = '#ffffff';
  @property() current?: string;
  @property({attribute:false}) version = 0;
  @property({attribute:false}) invalidHex?: string;
  @state() private expanded = false;
  private resize?: ResizeObserver;
  get rawHex() {
    return this.querySelector<HTMLInputElement>('.hex-field')?.value ?? '';
  }
  @property({attribute:false}) swatches: {label:string;hex:string}[]=[];
  @state() private value = '#ffffff';
  @state() private space:Space='oklch';
  @state() private hue = 0;
  @state() private harmony='Tones';
  @state() private invalid=false;
  private wheel?:iro.ColorPicker;
  private syncingWheel = false;

  connectedCallback(){
    super.connectedCallback();
    const start = this.current && /^#[\da-f]{6}$/i.test(this.current) ? this.current.toLowerCase() : this.initial;
    this.value = start;
  }
  firstUpdated(){
    this.wheel=iro.ColorPicker(this.querySelector<HTMLElement>('.wheel')!,{
      color:this.value,width:264,handleRadius:9,padding:7,sliderSize:13,margin:24,
      layout:[{component:iro.ui.Wheel,options:{wheelLightness:false}},{component:iro.ui.Slider,options:{sliderType:'value'}}]
    });
    this.resize = new ResizeObserver(() => this.resizeWheel());
    this.resize.observe(this);
    this.wheel.on('input:change',(c:iro.Color)=>{
      if(this.syncingWheel)return;
      this.choose(c.hexString,false);
    });
  }
  disconnectedCallback(){
    this.resize?.disconnect();
    super.disconnectedCallback();
  }
  private resizeWheel(){
    const width = getComputedStyle(this.querySelector('.studio')!).getPropertyValue('--wheel-size');
    this.wheel?.resize(parseInt(width, 10) || 264);
  }
  protected updated(changed: Map<string, unknown>){
    if(changed.has('expanded')) this.resizeWheel();
    if((changed.has('current') || changed.has('version') || changed.has('invalidHex')) && this.current && /^#[\da-f]{6}$/i.test(this.current)){
      const next = this.current.toLowerCase();
      if(next !== this.value || changed.has('version') || changed.has('invalidHex')){
        this.value = next;
        this.invalid = this.invalidHex !== undefined;
        const h = new Color(this.value).to('oklch').coords[2];
        if(h!=null && Number.isFinite(h)) this.hue = h;
        if(this.wheel){
          this.syncingWheel = true;
          this.wheel.color.hexString = this.value;
          this.syncingWheel = false;
        }
        const field = this.querySelector<HTMLInputElement>('.hex-field');
        if(field) field.value = this.invalidHex ?? this.value;
      }
    }
  }
  private onInputKeyDown(e: KeyboardEvent) {
    if (e.key === 'Enter' || e.key === 'Escape') {
      e.stopPropagation();
      if (e.key === 'Escape') (e.currentTarget as HTMLElement).blur();
    }
  }
  private choose(next:string,sync=true){
    const color = next.trim().replace(/^#?/,'#');
    this.invalid=!/^#[\da-f]{6}$/i.test(color);
    if(!this.invalid){
      this.value=color.toLowerCase();
      const h = new Color(this.value).to('oklch').coords[2];
      if(h!=null && Number.isFinite(h)) this.hue=h;
      if(sync && this.wheel){
        this.syncingWheel = true;
        this.wheel.color.hexString=this.value;
        this.syncingWheel = false;
      }
      const field=this.querySelector<HTMLInputElement>('.hex-field');
      if(field && field!==document.activeElement) field.value=this.value;
    }
    this.dispatchEvent(new CustomEvent('picked',{detail:this.invalid?null:this.value}));
  }
  private async sample(){
    if(!Dropper)return;
    try {this.choose((await new Dropper().open()).sRGBHex);} catch { /* Native picker cancelled. */ }
  }
  private channels(color:Color){
    const current=color.to(this.space);
    const factor=this.space==='srgb'?255:1;
    return spaces[this.space].map(([name,max,step],i)=>{
      const num=current.coords[i];
      const v=num==null || !Number.isFinite(num) ? (name==='Hue'?this.hue:0) : num*factor;
      const at=(x:number)=>{
        const next=current.clone();
        next.coords[i]=x/factor;
        if(this.space==='oklch' && next.coords[2]==null)next.coords[2]=this.hue;
        return hex(next);
      };
      const ramp=Array.from({length:19},(_,j)=>at(j*max/18)).join(',');
      const update=(event:Event)=>{
        const x=(event.target as HTMLInputElement).valueAsNumber;
        if(Number.isFinite(x)){
          if(name==='Hue')this.hue=x;
          this.choose(at(Math.max(0,Math.min(max,x))));
        }
      };
      const shown=v.toFixed(step===1?0:3);
      return html`<label class="channel">
        <span>${name}</span>
        <input type="range" min="0" max=${max} step=${step} .value=${shown} style="background:linear-gradient(90deg,${ramp})" @input=${update} @keydown=${this.onInputKeyDown} />
        <input type="number" aria-label=${name+' value'} min="0" max=${max} step=${step} .value=${shown} @change=${update} @keydown=${this.onInputKeyDown} />
      </label>`;
    });
  }
  render(){
    const color=new Color(this.value);
    const [l,c,h]=color.to('oklch').coords;
    const tone=(light:number,hue:number)=>hex(new Color('oklch',[light,c||0,hue]));
    const angle=h!=null&&Number.isFinite(h)?h:this.hue;
    const tones=Array.from({length:11},(_,i)=>this.harmony==='Tones'
      ?tone(.16+.08*i,angle)
      :tone(l||.5,(angle+(i-5)*(this.harmony==='Analogous'?8:360/11)+360)%360));
    const ink=(v:string)=>new Color(v).luminance>.31?'#14151b':'white';
    return html`<div class="studio ${this.expanded ? 'expanded' : ''}" style="--chosen:${this.value}">
      <div class="wheel-pane">
        <div class="wheel"></div>
        <button class="expand-wheel" aria-pressed=${this.expanded}
          @click=${()=>this.expanded=!this.expanded}>${this.expanded?'Compact wheel':'Expand wheel'}</button>
        <div class="palette">${this.swatches.map(s=>html`<button title=${s.label} aria-label=${s.label}
          style="background:${s.hex}" @click=${()=>this.choose(s.hex)}></button>`)}
          <span>Pipeline colors</span></div>
      </div>
      <div class="mix-pane">
        <div class="color-pair">
          <button style="background:${this.initial};color:${ink(this.initial)}" title="Restore original" @click=${()=>this.choose(this.initial)}>Original</button>
          <span style="background:${this.value};color:${ink(this.value)}">New</span>
        </div>
        <div class="color-tools">
          <input class="hex-field" aria-label="Hex color" aria-invalid=${this.invalid} .value=${this.invalidHex ?? this.value}
            @keydown=${this.onInputKeyDown}
            @input=${(e:Event)=>this.choose((e.target as HTMLInputElement).value)}
            @change=${()=>{if(!this.invalid)this.choose(this.value)}} />
          ${Dropper?html`<button title="Sample screen color" aria-label="Sample screen color" @click=${this.sample}>
            <svg width="17" height="17" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8"><path d="m9 6 9 9m-7-7L3 16l-1 5 5-1 8-8m-3-4 5-5a3 3 0 0 1 4 4l-5 5"/></svg>
          </button>`:nothing}
          <span class="spacer"></span>
          <select aria-label="Color space" .value=${this.space} @change=${(e:Event)=>this.space=(e.target as HTMLSelectElement).value as Space}>
            <option value="oklch">OKLCH</option><option value="srgb">RGB</option><option value="hsl">HSL</option>
          </select>
        </div>
        ${this.channels(color)}
        <div class="harmonies">${['Tones','Analogous','Spectrum'].map(h=>html`<button aria-pressed=${h===this.harmony} class=${h===this.harmony?'active':''} @click=${()=>this.harmony=h}>${h}</button>`)}</div>
        <div class="ramp">${tones.map(t=>html`<button title=${t} aria-label=${t} style="background:${t}" @click=${()=>this.choose(t)}></button>`)}</div>
      </div>
    </div>`;
  }
}
