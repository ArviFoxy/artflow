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

export interface RoutedEdge extends DisplayEdge {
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

/**
 * Resolves visible nodes and composes transitive edges across hidden nodes:
 * if `u -> h1 -> ... -> v` with `h*` hidden, emits a dotted composed edge `u ..> v`.
 */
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
    let list = outgoing.get(e.from_node);
    if (!list) {
      list = [];
      outgoing.set(e.from_node, list);
    }
    list.push(e);
  }

  const displayEdges: DisplayEdge[] = [];
  const seenComposed = new Map<string, DisplayEdge>();

  for (const e of pipe.edges) {
    if (hiddenSet.has(e.from_node)) continue;
    if (!hiddenSet.has(e.to_node)) {
      displayEdges.push({ edge: e, composed: false, viaHidden: [] });
      continue;
    }

    // BFS/DFS through consecutive hidden nodes to compose `u -> hidden* -> v`.
    const stack: Array<{ nodeId: string; path: string[] }> = [
      { nodeId: e.to_node, path: [e.to_node] },
    ];
    while (stack.length > 0) {
      const cur = stack.pop()!;
      const nextEdges = outgoing.get(cur.nodeId) ?? [];
      for (const ne of nextEdges) {
        if (hiddenSet.has(ne.to_node)) {
          if (!cur.path.includes(ne.to_node)) {
            stack.push({ nodeId: ne.to_node, path: [...cur.path, ne.to_node] });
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

/** Converts orthogonal ELK bend points into a clean rounded-corner SVG path. */
function roundedPolylinePath(points: ElkPoint[], radius = 10): string {
  if (points.length === 0) return '';
  if (points.length === 1) return `M ${points[0].x} ${points[0].y}`;
  if (points.length === 2) {
    const [a, b] = points;
    const dx = Math.max(24, Math.abs(b.x - a.x) * 0.42);
    return `M ${a.x} ${a.y} C ${a.x + dx} ${a.y}, ${b.x - dx} ${b.y}, ${b.x} ${b.y}`;
  }
  const parts: string[] = [`M ${points[0].x} ${points[0].y}`];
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
      parts.push(`L ${curr.x} ${curr.y}`);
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
  parts.push(`L ${last.x} ${last.y}`);
  return parts.join(' ');
}

function buildElkLeaf(node: ResolvedNode, sz: NodeSize): ElkNode {
  const ports = [
    ...node.inputs.map((inp, idx) => ({
      id: `${node.id}:in:${inp.name}`,
      x: 0,
      y: 41 + idx * 19,
      width: 1,
      height: 1,
      layoutOptions: { 'elk.port.side': 'WEST' },
    })),
    ...node.outputs.map((out, idx) => ({
      id: `${node.id}:out:${out.name}`,
      x: sz.w,
      y: 41 + idx * 19,
      width: 1,
      height: 1,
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
  const grouped: Record<string, ResolvedNode[]> = {};
  const ungrouped: ResolvedNode[] = [];

  for (const id of visibleIds) {
    const node = pipe.nodes[id];
    if (node.group && groupDefs[node.group]) {
      (grouped[node.group] ??= []).push(node);
    } else {
      ungrouped.push(node);
    }
  }

  const orderedGroupIds = Object.keys(grouped).sort((a, b) => {
    const oa = groupDefs[a]?.order ?? 999;
    const ob = groupDefs[b]?.order ?? 999;
    return oa !== ob ? oa - ob : a.localeCompare(b);
  });

  const children: ElkNode[] = [];

  for (const gid of orderedGroupIds) {
    const members = grouped[gid];
    children.push({
      id: `group:${gid}`,
      children: members.map((n) => buildElkLeaf(n, sizes[n.id])),
      layoutOptions: {
        'elk.padding': '[top=38,left=16,bottom=16,right=16]',
        'elk.spacing.nodeNode': '18',
        'elk.layered.spacing.nodeNodeBetweenLayers': '46',
      },
    });
  }

  for (const n of ungrouped) {
    children.push(buildElkLeaf(n, sizes[n.id]));
  }

  const elkEdges: ElkExtendedEdge[] = displayEdges.map((de, idx) => ({
    id: `e:${idx}`,
    sources: [`${de.edge.from_node}:out:${de.edge.from_socket}`],
    targets: [`${de.edge.to_node}:in:${de.edge.to_socket}`],
  }));

  const graph: ElkNode = {
    id: 'root',
    children,
    edges: elkEdges,
    layoutOptions: {
      'elk.algorithm': 'layered',
      'elk.direction': 'RIGHT',
      'elk.hierarchyHandling': 'INCLUDE_CHILDREN',
      'elk.edgeRouting': 'ORTHOGONAL',
      'elk.layered.crossingMinimization.strategy': 'LAYER_SWEEP',
      'elk.layered.nodePlacement.strategy': 'BRANDES_KOEPF',
      'elk.spacing.nodeNode': '24',
      'elk.layered.spacing.nodeNodeBetweenLayers': '64',
      'elk.spacing.edgeNode': '16',
      'elk.spacing.edgeEdge': '10',
      'elk.layered.spacing.edgeNodeBetweenLayers': '22',
      'elk.padding': '[top=32,left=32,bottom=32,right=32]',
    },
  };

  const laidOut = await elk.layout(graph);

  const nodes: Record<string, PositionedNode> = {};
  const groups: PositionedGroup[] = [];

  for (const child of laidOut.children ?? []) {
    const cx = child.x ?? 0;
    const cy = child.y ?? 0;
    if (child.id.startsWith('group:')) {
      const gid = child.id.slice('group:'.length);
      const def = groupDefs[gid];
      groups.push({
        id: gid,
        title: def?.title ?? gid,
        color: def?.color ?? '#64748b',
        x: cx,
        y: cy,
        w: child.width ?? 200,
        h: child.height ?? 160,
      });
      for (const leaf of child.children ?? []) {
        const sz = sizes[leaf.id];
        nodes[leaf.id] = {
          x: cx + (leaf.x ?? 0),
          y: cy + (leaf.y ?? 0),
          w: sz.w,
          h: sz.h,
          thumbH: sz.thumbH,
        };
      }
    } else {
      const sz = sizes[child.id];
      nodes[child.id] = {
        x: cx,
        y: cy,
        w: sz.w,
        h: sz.h,
        thumbH: sz.thumbH,
      };
    }
  }

  const routedMap = new Map<string, ElkPoint[]>();
  const collectEdges = (container: ElkNode, ox: number, oy: number) => {
    for (const e of (container.edges ?? []) as ElkExtendedEdge[]) {
      const sec = e.sections?.[0];
      if (!sec) continue;
      const pts: ElkPoint[] = [
        { x: ox + sec.startPoint.x, y: oy + sec.startPoint.y },
        ...(sec.bendPoints ?? []).map((bp) => ({ x: ox + bp.x, y: oy + bp.y })),
        { x: ox + sec.endPoint.x, y: oy + sec.endPoint.y },
      ];
      routedMap.set(e.id, pts);
    }
    for (const ch of container.children ?? []) {
      collectEdges(ch, ox + (ch.x ?? 0), oy + (ch.y ?? 0));
    }
  };
  collectEdges(laidOut, 0, 0);

  const edges: RoutedEdge[] = displayEdges.map((de, idx) => {
    const pts = routedMap.get(`e:${idx}`);
    if (pts && pts.length >= 2) {
      return { ...de, pathD: roundedPolylinePath(pts, 10) };
    }
    const fr = nodes[de.edge.from_node];
    const tr = nodes[de.edge.to_node];
    const from = pipe.nodes[de.edge.from_node];
    const to = pipe.nodes[de.edge.to_node];
    if (!fr || !tr || !from || !to) return { ...de, pathD: '' };
    const outIdx = Math.max(0, from.outputs.findIndex((o) => o.name === de.edge.from_socket));
    const inIdx = Math.max(0, to.inputs.findIndex((i) => i.name === de.edge.to_socket));
    return {
      ...de,
      pathD: roundedPolylinePath([
        { x: fr.x + fr.w, y: fr.y + 41 + outIdx * 19 },
        { x: tr.x, y: tr.y + 41 + inIdx * 19 },
      ]),
    };
  });

  return {
    visibleNodeIds: visibleIds,
    nodes,
    groups,
    edges,
    width: Math.max(800, Math.ceil((laidOut.width ?? 800) + 48)),
    height: Math.max(600, Math.ceil((laidOut.height ?? 600) + 48)),
  };
}
