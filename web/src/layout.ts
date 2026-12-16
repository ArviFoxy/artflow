import ELK, { type ElkExtendedEdge, type ElkNode, type ElkPoint } from 'elkjs/lib/elk.bundled.js';
import type { ResolvedEdge, ResolvedNode, ResolvedPipeline } from './types';

export interface NodeSize {
  w: number;
  h: number;
  thumbH: number;
}

export interface PositionedNode {
  x: number;
  y: number;
  w: number;
  h: number;
  thumbH: number;
}

export interface PositionedGroup {
  id: string;
  title: string;
  color: string;
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface DisplayEdge {
  edge: ResolvedEdge;
  /** True when this edge composes through one or more hidden intermediate nodes. */
  composed: boolean;
  viaHidden: string[];
}

export interface DisplayWire extends DisplayEdge {
  members: ResolvedEdge[];
  fromGroup?: string;
  toGroup?: string;
}

export interface RoutedEdge extends DisplayWire {
  fromPort?: ElkPoint;
  toPort?: ElkPoint;
  pathD: string;
}

export interface ElkLayoutResult {
  visibleNodeIds: string[];
  nodes: Record<string, PositionedNode>;
  groups: PositionedGroup[];
  edges: RoutedEdge[];
  width: number;
  height: number;
}

const elk = new ELK();

/** Collapse each path through hidden nodes, including dependencies that change type. */
export function resolveVisibleGraph(
  pipe: ResolvedPipeline,
  showHidden: boolean
): { visibleIds: string[]; displayEdges: DisplayEdge[] } {
  const hiddenSet = new Set<string>();
  if (!showHidden) {
    for (const id of pipe.topo_order) {
      if (pipe.nodes[id]?.hidden) {
        hiddenSet.add(id);
      }
    }
  }

  const visibleIds = pipe.topo_order.filter((id) => !hiddenSet.has(id));
  if (hiddenSet.size === 0) {
    return {
      visibleIds,
      displayEdges: pipe.edges.map((edge) => ({ edge, composed: false, viaHidden: [] })),
    };
  }

  const outgoing = new Map<string, ResolvedEdge[]>();
  for (const e of pipe.edges) {
    let outList = outgoing.get(e.from_node);
    if (!outList) {
      outList = [];
      outgoing.set(e.from_node, outList);
    }
    outList.push(e);
  }

  const displayEdges: DisplayEdge[] = [];
  const seenComposed = new Map<string, DisplayEdge>();

  for (const e of pipe.edges) {
    if (hiddenSet.has(e.from_node)) continue;
    if (!hiddenSet.has(e.to_node)) {
      displayEdges.push({ edge: e, composed: false, viaHidden: [] });
      continue;
    }

    const stack: Array<{ nodeId: string; path: string[] }> = [
      { nodeId: e.to_node, path: [e.to_node] },
    ];
    while (stack.length > 0) {
      const cur = stack.pop()!;
      const nextEdges = outgoing.get(cur.nodeId) ?? [];
      for (const ne of nextEdges) {
        if (hiddenSet.has(ne.to_node)) {
          if (!cur.path.includes(ne.to_node)) {
            stack.push({
              nodeId: ne.to_node,
              path: [...cur.path, ne.to_node],
            });
          }
        } else {
          const key = `${e.from_node}.${e.from_socket}->${ne.to_node}.${ne.to_socket}`;
          const existing = seenComposed.get(key);
          if (existing) {
            for (const h of cur.path) {
              if (!existing.viaHidden.includes(h)) existing.viaHidden.push(h);
            }
          } else {
            const composedEdge: DisplayEdge = {
              edge: {
                from_node: e.from_node,
                from_socket: e.from_socket,
                to_node: ne.to_node,
                to_socket: ne.to_socket,
                list_index: ne.list_index,
                value_type: ne.value_type,
              },
              composed: true,
              viaHidden: [...cur.path],
            };
            seenComposed.set(key, composedEdge);
            displayEdges.push(composedEdge);
          }
        }
      }
    }
  }

  return { visibleIds, displayEdges };
}

/**
 * First reduce complete columns (a group feeding a socket), then complete
 * rows. A group-to-group wire can only result from a full Cartesian product.
 * A single unconnected member prevents the corresponding reduction.
 */
export function bundleGroupEdges(
  edges: DisplayEdge[],
  nodeGroup: Map<string,string>,
  groups: Record<string,ResolvedNode[]>,
): DisplayWire[] {
  function reduce(wires:DisplayWire[], source:boolean) {
    const buckets = new Map<string,DisplayWire[]>();
    const result:DisplayWire[]=[];
    for(const wire of wires){
      const e=wire.edge;
      const group=nodeGroup.get(source?e.from_node:e.to_node);
      const other=nodeGroup.get(source?e.to_node:e.from_node);
      if(!group || group===other || groups[group].length<2){
        result.push(wire);
        continue;
      }
      // Preserve distinct external sockets, typed wires and dotted paths.
      const endpoint=source ? [e.to_node,e.to_socket]
        : wire.fromGroup ? [wire.fromGroup] : [e.from_node,e.from_socket];
      const key=JSON.stringify([group,endpoint,e.value_type,wire.composed]);
      const bucket=buckets.get(key) ?? [];
      bucket.push(wire);
      buckets.set(key,bucket);
    }
    for(const bucket of buckets.values()){
      const first=bucket[0];
      const covered=new Set(bucket.map(w=>source ? w.edge.from_node : w.edge.to_node));
      const group=nodeGroup.get(source?first.edge.from_node:first.edge.to_node)!;
      if(covered.size!==groups[group].length){
        result.push(...bucket);
        continue;
      }
      result.push({
        ...first,
        ...(source?{fromGroup:group}:{toGroup:group}),
        members:bucket.flatMap(w=>w.members),
        viaHidden:[...new Set(bucket.flatMap(w=>w.viaHidden))],
      });
    }
    return result;
  }
  return reduce(reduce(edges.map(e=>({...e,members:[e.edge]})),true),false);
}

/** Converts ELK routed points into a smooth rounded-corner SVG path. */
function roundedPolylinePath(points: ElkPoint[], radius = 14): string {
  if (points.length === 0) return '';
  if (points.length === 1) return `M ${points[0].x} ${points[0].y}`;
  if (points.length === 2) {
    const [a, b] = points;
    const dx = Math.max(32, Math.abs(b.x - a.x) * 0.44);
    return `M ${a.x.toFixed(1)} ${a.y.toFixed(1)} C ${(a.x + dx).toFixed(1)} ${a.y.toFixed(1)}, ${(b.x - dx).toFixed(1)} ${b.y.toFixed(1)}, ${b.x.toFixed(1)} ${b.y.toFixed(1)}`;
  }
  const parts: string[] = [`M ${points[0].x.toFixed(1)} ${points[0].y.toFixed(1)}`];
  for (let i = 1; i < points.length - 1; i++) {
    const prev = points[i - 1];
    const curr = points[i];
    const next = points[i + 1];
    const v1x = prev.x - curr.x;
    const v1y = prev.y - curr.y;
    const v2x = next.x - curr.x;
    const v2y = next.y - curr.y;
    const len1 = Math.hypot(v1x, v1y);
    const len2 = Math.hypot(v2x, v2y);
    const r = Math.min(radius, len1 * 0.45, len2 * 0.45);
    if (r < 0.5) {
      parts.push(`L ${curr.x.toFixed(1)} ${curr.y.toFixed(1)}`);
    } else {
      const p1x = curr.x + (v1x / len1) * r;
      const p1y = curr.y + (v1y / len1) * r;
      const p2x = curr.x + (v2x / len2) * r;
      const p2y = curr.y + (v2y / len2) * r;
      parts.push(`L ${p1x.toFixed(1)} ${p1y.toFixed(1)}`);
      parts.push(`Q ${curr.x.toFixed(1)} ${curr.y.toFixed(1)} ${p2x.toFixed(1)} ${p2y.toFixed(1)}`);
    }
  }
  const last = points[points.length - 1];
  parts.push(`L ${last.x.toFixed(1)} ${last.y.toFixed(1)}`);
  return parts.join(' ');
}

export function socketYOffset(index: number): number {
  return 42 + index * 19;
}

function buildElkLeaf(node: ResolvedNode, sz: NodeSize): ElkNode {
  const ports = [
    ...node.inputs.map((inp, idx) => ({
      id: `${node.id}:in:${inp.name}`,
      x: 0,
      y: socketYOffset(idx),
      width: 0,
      height: 0,
      layoutOptions: { 'elk.port.side': 'WEST' },
    })),
    ...node.outputs.map((out, idx) => ({
      id: `${node.id}:out:${out.name}`,
      x: sz.w,
      y: socketYOffset(idx),
      width: 0,
      height: 0,
      layoutOptions: { 'elk.port.side': 'EAST' },
    })),
  ];

  return {
    id: node.id,
    width: sz.w,
    height: sz.h,
    ports,
    layoutOptions: {
      'elk.portConstraints': 'FIXED_POS',
    },
  };
}

export async function runElkLayout(
  pipe: ResolvedPipeline,
  sizes: Record<string, NodeSize>,
  showHidden: boolean
): Promise<ElkLayoutResult> {
  const { visibleIds, displayEdges } = resolveVisibleGraph(pipe, showHidden);
  const groupDefs = pipe.groups ?? {};
  const nodeGroup = new Map<string, string>();
  const grouped: Record<string, ResolvedNode[]> = {};
  const ungrouped: ResolvedNode[] = [];

  for (const id of visibleIds) {
    const node = pipe.nodes[id];
    if (node.group && groupDefs[node.group]) {
      nodeGroup.set(id, node.group);
      (grouped[node.group] ??= []).push(node);
    } else {
      ungrouped.push(node);
    }
  }

  const wires=bundleGroupEdges(displayEdges,nodeGroup,grouped);
  // Give ELK the actual reference order for groups feeding an ordered list.
  for (const [id,children] of Object.entries(grouped)) {
    const list=wires.find(w=>w.fromGroup===id && w.members.every(m=>m.list_index!=null));
    if(!list)continue;
    const order=new Map(list.members.map(m=>[m.from_node,m.list_index!]));
    children.sort((a,b)=>order.get(a.id)!-order.get(b.id)!);
  }
  const orderedGroupIds = Object.keys(grouped).sort((a, b) => {
    const oa = groupDefs[a]?.order ?? 999;
    const ob = groupDefs[b]?.order ?? 999;
    return oa !== ob ? oa - ob : a.localeCompare(b);
  });

  // Route each group with boundary ports. The outer layout uses the same
  // ports at their resolved positions, so paths join at the frame exactly.
  const options = {
    'elk.algorithm': 'layered', 'elk.direction': 'RIGHT', 'elk.edgeRouting': 'ORTHOGONAL',
    'elk.layered.nodePlacement.strategy': 'NETWORK_SIMPLEX',
    'elk.layered.spacing.nodeNodeBetweenLayers': '46',
    'elk.layered.spacing.edgeEdgeBetweenLayers': '9',
    'elk.spacing.nodeNode': '18', 'elk.spacing.edgeNode': '12',
    'elk.spacing.edgeEdge': '9', 'elk.layered.thoroughness': '18',
    'elk.layered.considerModelOrder.strategy': 'NODES_AND_EDGES',
  };
  const leaf = (n: ResolvedNode) => buildElkLeaf(n, sizes[n.id]);
  const parts = new Map<string, ElkNode>();
  for (const id of orderedGroupIds) {
    parts.set(id, {
      id: 'group:' + id, children: grouped[id].map(leaf), edges: [], ports: [],
      layoutOptions: {...options, 'elk.layered.nodePlacement.strategy': 'SIMPLE', 'elk.portConstraints': 'FIXED_SIDE',
        'elk.padding': '[top=38,left=20,bottom=18,right=20]'},
    });
  }
  const rootEdges: ElkExtendedEdge[] = [];
  const wire = (id: string, a: string, b: string) => ({id, sources:[a], targets:[b]});
  const boundary = (g: ElkNode, name: string, side: string) => {
    const west = side === 'WEST';
    g.children!.push({
      id:name, width:0,height:0,
      layoutOptions:{'elk.layered.layering.layerConstraint':west?'FIRST':'LAST'},
      ports:[{id:name+':end',width:0,height:0,layoutOptions:{'elk.port.side':west?'EAST':'WEST'}}],
    });
    return name;
  };
  const framePorts=new Map<string,Set<string>>();
  function groupPort(g:ElkNode,side:string){
    const ports=framePorts.get(g.id) ?? new Set<string>();
    ports.add(side);
    framePorts.set(g.id,ports);
    return g.id+':'+side;
  }
  wires.forEach(({edge:e,fromGroup,toGroup}, i) => {
    const src = parts.get(nodeGroup.get(e.from_node) ?? '');
    const dst = parts.get(nodeGroup.get(e.to_node) ?? '');
    let a = e.from_node + ':out:' + e.from_socket;
    let b = e.to_node + ':in:' + e.to_socket;
    const key = String(i);
    if (src && src === dst) {
      src.edges!.push(wire(key, a, b));
      return;
    }
    if(src && fromGroup) a=groupPort(src,'EAST');
    else if (src) {
      const out = boundary(src, 'out:' + key, 'EAST');
      src.edges!.push(wire(key, a, out+':end'));
      a = out;
    }
    if(dst && toGroup) b=groupPort(dst,'WEST');
    else if (dst) {
      const input = boundary(dst, 'in:' + key, 'WEST');
      dst.edges!.push(wire(key, input+':end', b));
      b = input;
    }
    rootEdges.push(wire(key, a, b));
  });

  const frames = await Promise.all([...parts.values()].map(g => {
    if (!g.edges?.length) {
      g.layoutOptions = {...g.layoutOptions, 'elk.algorithm':'box','elk.aspectRatio':'1.0'};
    }
    return elk.layout(g);
  }));
  const root: ElkNode = await elk.layout({
    id:'root', edges:rootEdges,
    children:[...ungrouped.map(leaf), ...frames.map(g => ({
      id:g.id, width:g.width, height:g.height, ports:[...g.children!.filter(n=>!sizes[n.id]).map(n=>{
        const west = n.id.startsWith('in:');
        return {id:n.id, x:west?0:g.width!, y:n.y!,width:0,height:0,
          layoutOptions:{'elk.port.side':west?'WEST':'EAST'}};
      }), ...Array.from(framePorts.get(g.id)??[],side=>({
        id:g.id+':'+side,x:side==='WEST'?0:g.width!,y:g.height!/2,width:0,height:0,
        layoutOptions:{'elk.port.side':side},
      }))],
      layoutOptions:{'elk.portConstraints':'FIXED_POS'},
    }))],
    layoutOptions:{...options, 'elk.padding':'[top=12,left=12,bottom=12,right=12]',
      'elk.layered.crossingMinimization.forceNodeModelOrder':'true',
      'elk.layered.spacing.nodeNodeBetweenLayers':'68'},
  });
  const nodes: Record<string, PositionedNode> = {};
  const groups: PositionedGroup[] = [];
  const paths = new Map<string, Map<string,ElkPoint[]>>();
  function collect(g: ElkNode, x: number, y: number) {
    const routes = new Map<string,ElkPoint[]>();
    paths.set(g.id, routes);
    for (const e of g.edges ?? []) {
      const s = e.sections?.[0];
      if (!s) throw Error('Missing ELK route for ' + e.id);
      routes.set(e.id,[s.startPoint,...(s.bendPoints ?? []),s.endPoint].map(p=>({x:x+p.x,y:y+p.y})));
    }
    for (const child of g.children ?? []) {
      const cx = x + child.x!, cy = y + child.y!;
      const frame = frames.find(f=>f.id===child.id);
      if (frame) {
        const id = child.id.slice(6), def = groupDefs[id];
        groups.push({id,title:def.title,color:def.color ?? '#64748b',x:cx,y:cy,w:child.width!,h:child.height!});
        collect(frame,cx,cy);
      } else if (sizes[child.id]) nodes[child.id] = {...sizes[child.id],x:cx,y:cy};
    }
  }
  collect(root,0,0);
  const edges = wires.map((de,i)=>{
    const from = nodeGroup.get(de.edge.from_node), to = nodeGroup.get(de.edge.to_node);
    const points: ElkPoint[] = [];
    for (const key of new Set(['group:'+from,'root','group:'+to])) {
      for (const p of paths.get(key)?.get(String(i)) ?? []) {
        const prev = points.at(-1);
        if (!prev || Math.hypot(prev.x-p.x,prev.y-p.y)>0.01) points.push(p);
      }
    }
    return {...de,pathD:roundedPolylinePath(points,8),
      fromPort:de.fromGroup ? points[0] : undefined,
      toPort:de.toGroup ? points.at(-1) : undefined,
    };
  });
  return {nodes,groups,edges,visibleNodeIds:visibleIds,width:root.width!,height:root.height!};
}
