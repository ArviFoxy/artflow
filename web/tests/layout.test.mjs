import test from 'node:test';
import assert from 'node:assert/strict';
import { runElkLayout, socketYOffset } from '../src/layout.ts';

const names = ['source', 'mask', 'texture', 'blend', 'check', 'output'];
const groups = { layers: { title: 'Layers' }, finish: { title: 'Finish' } };
const nodes = Object.fromEntries(names.map(id => [id, {
  id,
  group: ['texture','blend'].includes(id) ? 'layers' : id === 'check' ? 'finish' : null,
  hidden: id === 'check' || id === 'blend',
  inputs: [{name:'input'}, {name:'mask'}], outputs:[{name:'result'}],
}]));
const edge = (from_node, to_node, to_socket = 'input', value_type = 'image') =>
  ({from_node, from_socket:'result', to_node, to_socket, value_type});
const edges = [
  edge('source','texture'), edge('texture','blend'), edge('mask','blend','mask','scalar'),
  edge('blend','check'), edge('check','output'),
];
const pipeline = { nodes, topo_order: names, groups, edges };
const sizes = Object.fromEntries(names.map((id,i) => [id,{w:180,h:90+i*20,thumbH:0}]));

for (const expanded of [false,true]) {
  test(expanded ? 'Routes through multiple groups' : 'Collapses chains including type-changing inputs', async () => {
    const layout = await runElkLayout(pipeline,sizes,expanded);
    assert.equal(layout.groups.length, expanded ? 2 : 1);
    assert.equal(layout.edges.length, expanded ? 5 : 3);
    const collapsed = layout.edges.filter(e => e.composed);
    assert.equal(collapsed.length, expanded ? 0 : 2);
    for (const wire of collapsed) assert.deepEqual(wire.viaHidden,['blend','check']);
    for (const {edge:e, pathD} of layout.edges) {
      const src = layout.nodes[e.from_node], dst = layout.nodes[e.to_node];
      assert.ok(src.x + src.w < dst.x);
      const numbers = pathD.match(/-?[0-9.]+/g).map(Number);
      const input = e.to_socket === 'mask' ? 1 : 0;
      const expected = [src.x+src.w,src.y+socketYOffset(0),dst.x,dst.y+socketYOffset(input)];
      [...numbers.slice(0,2),...numbers.slice(-2)].forEach((v,i)=>assert.ok(Math.abs(v-expected[i])<0.1));
    }
  });
}

import {liveOutputs} from '../src/live.ts';
test('A changed palette invalidates only outputs that depend on that input',()=>{
  const graph={topo_order:['input','other','image','sheet'],nodes:{
    input:{execution_class:'loader',bindings:{}},other:{execution_class:'loader',bindings:{}},
    image:{bindings:{source:[{node:'input'}]}},sheet:{bindings:{images:[{node:'image'}]}},
  }};
  const run={graph,nodes:Object.fromEntries(graph.topo_order.map(id=>[id,{work_key:id}]))};
  const keys={input:'edited',other:'other'};
  const before=liveOutputs(graph,[run],keys);
  assert.deepEqual([...before.stale],['input','image','sheet']);
  assert.equal(before.nodes.other.work_key,'other');
  const refreshed={graph,nodes:{input:{work_key:'edited'},image:{work_key:'new-image'}}};
  const after=liveOutputs(graph,[refreshed,run],keys);
  assert.deepEqual([...after.stale],['sheet']);
  assert.equal(after.nodes.image.work_key,'new-image');
});

import {priorVersions} from '../src/live.ts';
test('Node versions ignore other targets, empty results and identical outputs but retain reversions',()=>{
  const run=(started_at,hash,status='succeeded',pipeline_id='drawing')=>({
    started_at,pipeline_id,nodes:{shape:{status,work_key:started_at,outputs:{rgba:{png_sha256:hash}}},
      unrelated:{status:'succeeded',outputs:{rgba:{png_sha256:started_at}}}},
  });
  const runs=[run('9','new'),run('8','new','cached'),run('7','ignored','blocked'),
    run('6','ignored','succeeded','other'),run('5','old'),run('4','old'),run('3','new')];
  const dates=priorVersions(runs,'drawing','shape',runs[0].nodes.shape).map(v=>v.run.started_at);
  assert.deepEqual(dates,['4','3']);
  assert.deepEqual(priorVersions(runs,'drawing','shape',runs[4].nodes.shape,'5').map(v=>v.run.started_at),['3']);
});

test('A revised prompt keeps the last paid image visible until a matching image succeeds',()=>{
  const graph={topo_order:['prompt','paint'],nodes:{
    prompt:{execution_class:'loader',bindings:{}},paint:{uses:'provider',bindings:{prompt:[{node:'prompt'}]}},
  }};
  const run=(key,status,png)=>({graph,nodes:{prompt:{work_key:key},
    paint:{work_key:key+'-paint',status,preview_png_sha256:png}}});
  const original=run('old','succeeded','original');
  const keys={prompt:'edited'};
  for(const earlier of [[],[run('edited','prepared',null)],[run('edited','failed',null)]]){
    const view=liveOutputs(graph,[...earlier,original],keys);
    assert.equal(view.previews.paint.preview_png_sha256,'original');
    assert.ok(view.stale.has('paint'));
    assert.notEqual(view.nodes.paint?.preview_png_sha256,'original');
  }
  const refreshed=liveOutputs(graph,[run('edited','succeeded','new'),original],keys);
  assert.ok(!refreshed.stale.has('paint'));
  assert.equal(refreshed.previews.paint.preview_png_sha256,'new');
});

import {sameNode,submitRun} from '../src/execution.ts';
import {createHash} from 'node:crypto';
test('A local click requests only the selected node with cache reuse',async()=>{
  const target={pipeline_id:'test',node_id:'thumb'};
  const calls=[];
  const result=await submitRun(async command=>{
    calls.push(command);
    return {run:'complete'};
  },target);
  assert.equal(result,'complete');
  assert.deepEqual(calls,[{...target,mode:'single'}]);
});

test('A paid click uses the frozen receipt once and scopes activity to its own node',async()=>{
  const target={pipeline_id:'test',node_id:'paint'};
  const paid={model:'demo',prompt:'A still life'};
  const preparation={...target,model:paid.model,prompt_sha256:createHash('sha256').update(paid.prompt).digest('hex'),
    prep_id:'receipt',request_digest:'digest'};
  const calls=[];
  const send=async c=>{
    calls.push(c);
    return c.prep_id?{run:'complete'}:{preparation};
  };
  assert.ok(!sameNode(target,'test','source'));
  assert.ok(!sameNode(target,'other','paint'));
  assert.equal(await submitRun(send,target,paid),'complete');
  assert.deepEqual(calls,[{...target,mode:'single'},
    {...target,mode:'single',prep_id:'receipt',request_digest:'digest'}]);
  for (const mismatch of [{...paid,prompt:'different'},{...paid,model:'different'},undefined]) {
    await assert.rejects(submitRun(send,target,mismatch));
  }
  assert.equal(calls.filter(c=>c.prep_id).length,1);
});

function groupedFixture(pairs) {
  const topo_order=['a','b','c','d','outside'];
  const nodes=Object.fromEntries(topo_order.map(id=>[id,{
    id,group:['a','b'].includes(id)?'left':id==='outside'?null:'right',
    inputs:[{name:'input'},{name:'mask'}],outputs:[{name:'result'}],
  }]));
  const graph={topo_order,nodes,groups:{left:{title:'Left'},right:{title:'Right'}},
    edges:pairs.map(pair=>edge(...pair))};
  const dimensions=Object.fromEntries(topo_order.map(id=>[id,{w:160,h:120,thumbH:0}]));
  return runElkLayout(graph,dimensions,false);
}

test('A complete group connection routes once from frame to frame',async()=>{
  const result=await groupedFixture([['a','c'],['a','d'],['b','c'],['b','d']]);
  assert.equal(result.edges.length,1);
  const wire=result.edges[0];
  assert.equal(wire.members.length,4);
  const [left,right]=['left','right'].map(id=>result.groups.find(g=>g.id===id));
  assert.equal(wire.fromGroup,'left');
  assert.equal(wire.toGroup,'right');
  assert.deepEqual(wire.fromPort,{x:left.x+left.w,y:left.y+left.h/2});
  assert.deepEqual(wire.toPort,{x:right.x,y:right.y+right.h/2});
  assert.ok(wire.fromPort.x<wire.toPort.x);
});

test('Incomplete groups keep specific endpoints and never imply missing connections',async()=>{
  const {edges}=await groupedFixture([['a','c'],['b','c'],['a','d']]);
  assert.equal(edges.length,2);
  const merged=edges.find(w=>w.fromGroup);
  assert.equal(merged.edge.to_node,'c');
  assert.equal(merged.toGroup,undefined);
  assert.equal(merged.members.length,2);
  const single=edges.find(w=>!w.fromGroup);
  assert.equal(single.edge.from_node,'a');
  assert.equal(single.edge.to_node,'d');
  assert.equal(single.toGroup,undefined);
});

test('Complete fan-out collapses, separate sockets and internal edges stay independent',async()=>{
  const {edges}=await groupedFixture([['outside','c'],['outside','d'],['a','outside'],['b','outside','mask'],['a','b']]);
  assert.equal(edges.length,4);
  const fanout=edges.find(w=>w.toGroup==='right');
  assert.equal(fanout.members.length,2);
  assert.equal(fanout.edge.from_node,'outside');
  assert.ok(edges.every(w=>!w.fromGroup));
});

test('A new sample for the same provider request makes the existing study stale',()=>{
  const graph={topo_order:['paint','study'],nodes:{
    paint:{execution_class:'provider',bindings:{}},
    study:{execution_class:'local',bindings:{images:[{node:'paint',socket:'rgba'}]}},
  }};
  const paint=png=>({work_key:'request',status:'succeeded',preview_png_sha256:png});
  const study={graph,nodes:{paint:paint('first'),study:{work_key:'study',status:'succeeded',preview_png_sha256:'sheet'}}};
  const view=liveOutputs(graph,[{graph,nodes:{paint:paint('second')}},study],{});
  assert.deepEqual([...view.stale],['study']);
  assert.equal(view.previews.study.preview_png_sha256,'sheet');
  assert.equal(view.nodes.paint.preview_png_sha256,'second');
});
