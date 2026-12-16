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
