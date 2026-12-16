import type {PrepRecord,RunRecord} from './types';

export interface RunTarget {pipeline_id:string; node_id:string}
type Mode='single'|'with_dependencies';
interface RunCommand extends RunTarget {
  mode:Mode;
  prep_id?:string;
  request_digest?:string;
}
interface Receipt {run:RunRecord; preparation?:PrepRecord}
export type SendRun = (command:RunCommand)=>Promise<Receipt>;

export function sameNode(target:RunTarget|null,pipeline:string,id:string){
  return target?.pipeline_id===pipeline && target.node_id===id;
}

/** One click authorizes at most one dispatch for the model and prompt shown.
 * Preparation is offline. The server consumes its receipt atomically and
 * rechecks the digest of every input. Never retry an ambiguous paid result.
 */
export async function submitRun(send:SendRun,target:RunTarget,mode:Mode,
  paid?:{model:string;prompt:string}):Promise<RunRecord>{
  const first=await send({...target,mode});
  if(!paid){
    if(first.preparation)throw Error('Node changed to a paid operation. Reload the graph.');
    return first.run;
  }
  const prep=first.preparation;
  const bytes=await crypto.subtle.digest('SHA-256',new TextEncoder().encode(paid.prompt));
  const hash=Array.from(new Uint8Array(bytes),v=>v.toString(16).padStart(2,'0')).join('');
  if(!prep || !sameNode(prep,target.pipeline_id,target.node_id) ||
      prep.model!==paid.model || prep.prompt_sha256!==hash){
    throw Error('The model or prompt changed. Check the updated inputs and run again.');
  }
  // Dependency refresh, if requested, was completed during preparation.
  return (await send({...target,mode:'single',prep_id:prep.prep_id,request_digest:prep.request_digest})).run;
}
