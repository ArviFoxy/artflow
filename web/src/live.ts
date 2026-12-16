import type { NodeRunRecord, ResolvedPipeline, RunRecord } from './types';

/** Reconcile partial runs with the current graph in topological order.
 * A downstream preview is valid only when all of its input records match.
 */
export function liveOutputs(pipe:ResolvedPipeline, runs:RunRecord[], sourceKeys:Record<string,string>){
  const nodes:Record<string,NodeRunRecord>={};
  const stale=new Set<string>();
  // The displayed image can outlive the inputs that produced it. Never pass
  // this fallback downstream as evidence that a dependency is current.
  const previews:Record<string,NodeRunRecord>={};
  for(const id of pipe.topo_order){
    const node=pipe.nodes[id];
    const latest=runs.find(r=>r.nodes[id]);
    if(!latest) continue;
    const matches=(run:RunRecord)=>{
      const prior=run.graph.nodes[id];
      return prior && prior.uses===node.uses &&
        JSON.stringify(prior.params)===JSON.stringify(node.params) &&
        JSON.stringify(prior.bindings)===JSON.stringify(node.bindings) &&
        (node.execution_class!=='loader' || sourceKeys[id]===run.nodes[id].work_key) &&
        Object.values(node.bindings).flat().every(b=>nodes[b.node] &&
          nodes[b.node].work_key===run.nodes[b.node]?.work_key);
    };
    if(matches(latest))nodes[id]=latest.nodes[id];
    else stale.add(id);
    if(node.execution_class==='loader')continue;
    const lastImage=runs.find(r=>r.nodes[id]?.preview_png_sha256 &&
      r.graph.nodes[id]?.uses===node.uses &&
      ['succeeded','cached','pinned_replay'].includes(r.nodes[id].status));
    if(lastImage){
      previews[id]=lastImage.nodes[id];
      if(!matches(lastImage)) stale.add(id);
    }
  }
  return {nodes,stale,previews};
}

export interface Version {
  run: RunRecord;
  record: NodeRunRecord;
}

function outputIdentity(record: NodeRunRecord) {
  // The serialized socket metadata contains immutable content addresses.
  return JSON.stringify(Object.entries(record.outputs).sort(([a],[b])=>a.localeCompare(b)));
}

/** Newest first. Keep reversions, but date each continuous version from
 * the first time its contents appeared, not the most recent cache hit. */
export function priorVersions(runs:RunRecord[], pipeline:string, node:string, current?:NodeRunRecord, before?:string) {
  const versions: Version[]=[];
  let last='';
  for(const run of runs){
    if(run.pipeline_id!==pipeline || (before && run.started_at>=before))continue;
    const record=run.nodes[node];
    if(!record || !['succeeded','cached','pinned_replay'].includes(record.status) ||
       !Object.keys(record.outputs).length) continue;
    const key=outputIdentity(record);
    if(key===last)versions[versions.length-1]={run,record};
    else versions.push({run,record});
    last=key;
  }
  if(current && versions.length && outputIdentity(versions[0].record)===outputIdentity(current))versions.shift();
  return versions;
}
