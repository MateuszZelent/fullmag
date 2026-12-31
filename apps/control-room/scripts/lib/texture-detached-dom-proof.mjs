// Summarize detached nodes without collecting or storing a heap snapshot or DOM text.
export function summarizeDetachedDom(detachedNodes, limit = 20000) {
  const counts = new Map();
  let visited = 0, retained = 0, truncated = false;
  const stack = [];
  const groups = new Map();
  const roots = new Set();
  let group;
  for (const entry of detachedNodes) {
    retained += Array.isArray(entry.retainedNodeIds) ? entry.retainedNodeIds.length : 0;
    if (entry.treeNode) {
      stack.push(entry.treeNode);
      roots.add(entry.treeNode);
    }
  }
  while (stack.length) {
    if (visited >= limit) { truncated = true; break; }
    const node = stack.pop();
    visited++;
    const tag = String(node.nodeName ?? "unknown").toLowerCase().replace(/[^a-z0-9#_-]/g, "").slice(0,40);
    const attrs = Array.isArray(node.attributes) ? node.attributes : [];
    const ci = attrs.indexOf("class");
    const classes = ci >= 0 ? String(attrs[ci+1] ?? "").split(/\s+/)
      .filter(c => /^[a-zA-Z_-][a-zA-Z0-9_-]{0,47}$/.test(c)).slice(0,2).sort() : [];
    const name = [tag,...classes].join(".");
    // DFS finishes a subtree before visiting the next detached root. Report
    // component classes separately so repeated SVG paths do not mask owners.
    if (roots.has(node)) {
      const component = [tag,...classes.filter(c => c.startsWith("fm-"))].join(".");
      group = groups.get(component) ?? {name:component,count:0,nodes:0};
      groups.set(component,group);
      group.count++;
    }
    group.nodes++;
    counts.set(name, (counts.get(name) ?? 0)+1);
    for (const key of ["children","shadowRoots","pseudoElements"]) {
      if (Array.isArray(node[key])) for (const child of node[key]) stack.push(child);
    }
    for (const key of ["contentDocument","templateContent","importedDocument"]) {
      if (node[key]) stack.push(node[key]);
    }
  }
  return {roots:detachedNodes.length,retained_node_ids:retained,visited_nodes:visited,truncated,
    root_groups:[...groups.values()].sort((a,b)=>b.nodes-a.nodes || a.name.localeCompare(b.name)).slice(0,12),
    top_names:[...counts].sort((a,b)=>b[1]-a[1] || a[0].localeCompare(b[0])).slice(0,12)
      .map(([name,count])=>({name,count}))};
}

export async function readDetachedDomProof(cdp) {
  let enabled = false;
  try {
    await cdp.send("HeapProfiler.collectGarbage");
    await cdp.send("DOM.enable");
    enabled = true;
    const {detachedNodes} = await cdp.send("DOM.getDetachedDomNodes");
    if (!Array.isArray(detachedNodes)) return {state:"unavailable",reason:"invalid_cdp_response"};
    return {state:"measured",...summarizeDetachedDom(detachedNodes)};
  } catch (error) {
    return {state:"unavailable",reason:String(error?.message ?? error).slice(0,160)};
  } finally {
    if (enabled) await cdp.send("DOM.disable").catch(()=>undefined);
  }
}
