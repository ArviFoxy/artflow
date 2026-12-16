import { LitElement, html, nothing } from 'lit';
import {customElement,property,state} from 'lit/decorators.js';
import {basicSetup} from 'codemirror';
import {EditorView} from '@codemirror/view';
import {yaml} from '@codemirror/lang-yaml';
import {linter} from '@codemirror/lint';
import {oneDark} from '@codemirror/theme-one-dark';
import {parseDocument,stringify} from 'yaml';
import {diffLines} from 'diff';
import './color-studio';
import type {Angles} from './direction';
import './editor.css';

interface Source {file:string; revision:string; text:boolean; value:unknown}

@customElement('source-editor')
export class SourceEditor extends LitElement {
  protected createRenderRoot(){return this;}
  @property() endpoint='';
  @property() heading='';
  @property({type:Boolean}) direction=false;
  @state() private angles?:Angles;
  @property({attribute:false}) swatches:{hex:string;label:string}[]=[];
  @state() private source?:Source;
  @state() private message='';
  @state() private saving=false;
  @state() private draft='';
  @state() private error='';
  private initial='';
  private color=false;
  private editor?:EditorView;

  private reset(){
    if(this.saving)return;
    this.dispatchEvent(new CustomEvent('reset-draft'));
  }
  private notify(){
    const dirty=this.saving || this.draft!==this.initial || !!this.error;
    this.dispatchEvent(new CustomEvent('dirty',{detail:{dirty,saving:this.saving}}));
  }
  protected updated(){
    if(this.isConnected)this.notify();
  }
  private protect=(e:BeforeUnloadEvent)=>{
    if(this.saving || this.initial!==this.draft){e.preventDefault(); e.returnValue=true;}
  };
  disconnectedCallback(){
    window.removeEventListener('beforeunload',this.protect);
    this.editor?.destroy();
    super.disconnectedCallback();
  }
  async firstUpdated(){
    window.addEventListener('beforeunload',this.protect);
    try {
      const res=await fetch(this.endpoint,{cache:'no-store'});
      const src=await res.json();
      if(!res.ok) throw Error(src.error);
      if(!this.isConnected)return;
      this.source=src;
      if(this.direction) this.angles=src.value;
      this.color=!src.text && typeof src.value==='string' && /^#[0-9a-f]{6}$/i.test(src.value);
      this.initial=this.draft=this.color||src.text?src.value:stringify(src.value);
      await this.updateComplete;
      if(!this.color && !this.direction && !src.text && this.isConnected){
        this.editor=new EditorView({parent:this.querySelector('.yaml-editor')!,doc:this.draft,
          extensions:[basicSetup,yaml(),oneDark,EditorView.lineWrapping,
            linter(view=>parseDocument(view.state.doc.toString()).errors.map(e=>({
              from:e.pos[0],to:Math.min(view.state.doc.length,e.pos[1]),severity:'error',message:e.message
            }))),
            EditorView.updateListener.of(update=>{if(update.docChanged)this.setYaml(update.state.doc.toString());})
          ]});

      }

    }catch(e){this.message=String(e);}
  }
  private setYaml(value:string){
    this.draft=value;
    try{
      const doc=parseDocument(value);
      if(doc.errors.length) throw doc.errors[0];
      if(doc.warnings.length) throw doc.warnings[0];
      const next=doc.toJS({maxAliasCount:0});
      if(JSON.stringify(next)===JSON.stringify(this.source?.value))throw Error('Change a value to save. Formatting and comments stay in the source file.');
      this.error='';
    }catch(e){this.error=value===this.initial?'':String(e).split('\n')[0];}
  }
  private async save(){
    if(!this.source||this.saving||this.error||this.initial===this.draft)return;
    this.saving=true;
    this.message='';
    try{
      const value=this.source.text||this.color?this.draft:parseDocument(this.draft).toJS({maxAliasCount:0});
      const res=await fetch(this.endpoint,{method:'POST',headers:{
        'Content-Type':'application/json',
        'X-Artflow-Session':document.querySelector<HTMLMetaElement>('meta[name="artflow-session"]')?.content??''
      },body:JSON.stringify({revision:this.source.revision,value})});
      if(!res.ok) throw Error(res.headers.get('content-type')?.includes('application/json')?(await res.json()).error:await res.text());
      this.initial=this.draft;
      this.dispatchEvent(new CustomEvent('saved',{detail:this.source.file}));
    }catch(e){this.message=String(e);}
    finally{this.saving=false;}
  }
  render(){
    const src=this.source;
    const changed=this.initial!==this.draft;
    return html`<div class="edit-inline">
      <div class="source-file">${src?.file}</div>
      <div class="edit-body" ?inert=${this.saving}>
      ${!src ? nothing : this.angles
        ? html`<direction-dial editable .angles=${this.angles} @direction-change=${(event:CustomEvent<Angles>)=>{
            this.angles=event.detail;
            this.draft=stringify(this.angles);
          }}></direction-dial>`
        : this.color
        ? html`<color-studio .initial=${src.value} .swatches=${this.swatches} @picked=${(e:CustomEvent)=>{
          this.error=e.detail?'':'Enter a six-digit hex color';
          if(e.detail)this.draft=e.detail;
        }}></color-studio>`
        : src.text ? html`<textarea aria-label=${this.heading} .value=${this.initial}
           @input=${(e:Event)=>this.draft=(e.target as HTMLTextAreaElement).value}></textarea>`
        : html`<div class="yaml-editor"></div>`}
      ${changed&&!this.color?html`<details><summary>Review changes</summary>
        <pre class="edit-diff">${diffLines(this.initial,this.draft).map(p=>html`<span class=${p.added?'add':p.removed?'del':''}>${p.value}</span>`)}</pre>
      </details>`:nothing}
      </div>
      ${this.error||this.message?html`<p role="alert">${this.error||this.message}</p>`:nothing}
      ${changed||this.error?html`<footer>
        <button ?disabled=${this.saving} @click=${this.reset}>Discard</button>
        <button class="primary" ?disabled=${!changed||!!this.error||this.saving} @click=${this.save}>${this.saving?'Saving...':'Save & commit'}</button>
      </footer>`:nothing}
    </div>`;
  }
}
