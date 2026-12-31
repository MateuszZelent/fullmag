import test from "node:test";
import assert from "node:assert/strict";
import { summarizeDetachedDom, readDetachedDomProof } from "./texture-detached-dom-proof.mjs";

test("groups growing detached roots by component without collecting module IDs or user classes", () => {
  const tree = {nodeName:"SECTION",attributes:["class","fm-tools private","data-portal-module-id","private"],
    children:[{nodeName:"BUTTON",attributes:["class","fm-button"]}]};
  const items = [{treeNode:tree},{treeNode:tree},{treeNode:{nodeName:"DIV"}}];
  const result=summarizeDetachedDom(items);
  assert.deepEqual(result.root_groups,[
    {name:"section.fm-tools",count:2,nodes:4},{name:"div",count:1,nodes:1}
  ]);
  assert.equal(JSON.stringify(result.root_groups).includes("private"), false);
  assert.ok(summarizeDetachedDom(items,2).root_groups.reduce((n,r)=>n+r.nodes,0)<=2);
});

test("summarizes bounded node names and classes without exposing text or attributes", ()=>{
  const tree = {nodeName:"DIV",attributes:["class","fm-chart selected","title","private"],
    children:[{nodeName:"#text",nodeValue:"private text"},{nodeName:"CANVAS"}]};
  const result=summarizeDetachedDom([{treeNode:tree,retainedNodeIds:[1,2]}]);
  assert.equal(result.roots,1);
  assert.deepEqual(result.root_groups,[{name:"div.fm-chart",count:1,nodes:3}]);
  assert.equal(result.visited_nodes,3);
  assert.equal(result.retained_node_ids,2);
  assert.ok(result.top_names.some(x=>x.name==="div.fm-chart.selected"));
  assert.ok(!JSON.stringify(result).includes("private"));
  assert.equal(summarizeDetachedDom([{treeNode:tree}],1).truncated,true);
});
test("disables the DOM domain on success and unsupported Chromium", async ()=>{
  for (const unsupported of [false,true]) {
    const calls=[];
    const cdp={async send(method) {
      calls.push(method);
      if (method==="DOM.getDetachedDomNodes") {
        if (unsupported) throw new Error("not supported");
        return {detachedNodes:[]};
      }
      return {};
    }};
    const result=await readDetachedDomProof(cdp);
    assert.equal(result.state,unsupported?"unavailable":"measured");
    assert.deepEqual(calls,["HeapProfiler.collectGarbage","DOM.enable","DOM.getDetachedDomNodes","DOM.disable"]);
  }
});
