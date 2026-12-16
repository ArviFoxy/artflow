import type { NodeRunRecord, ResolvedPipeline, RunRecord } from './types';

/** Reconcile partial runs with the current graph in topological order.
 * A downstream preview is valid only when all of its input records match.
 */
export function liveOutputs(pipe:ResolvedPipeline, runs:RunRecord[], sourceKeys:Record<string,string>){
  const nodes:Record<string,NodeRunRecord>={};
  const stale=new Set<string>();
  for(const id of pipe.topo_order){
    const node=pipe.nodes[id];
    const run=runs.find(r=>r.nodes[id]);
    if(!run) continue;
    const prior=run.graph.nodes[id];
    const ref=run.nodes[id];
    if(!prior || prior.uses!==node.uses ||
       JSON.stringify(prior.params)!==JSON.stringify(node.params) ||
       JSON.stringify(prior.bindings)!==JSON.stringify(node.bindings) ||
       (node.execution_class==='loader' && sourceKeys[id]!==ref.work_key) ||
       Object.values(node.bindings).flat().some(b=>!nodes[b.node] ||
          nodes[b.node].work_key!==run.nodes[b.node]?.work_key)){
      stale.add(id);
    }else{
      nodes[id]=ref;
    }
  }
  return {nodes,stale};
}
