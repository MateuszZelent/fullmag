import { ScriptCommandInspectorPanel } from "../inspectors/script-command";

import { defineInspectorRoute, type InspectorRoute } from "./routeTypes";

/**
 * 5-context Dynamic Command Inspector route registry for bidirectional Python
 * script authoring (ADR 0090). All five contexts render exclusively through the
 * unified 8-slot `InspectorTemplate` in immediate `scriptBuffer` mode.
 */
export const SCRIPT_COMMAND_ROUTES: readonly InspectorRoute[] = [
  defineInspectorRoute({
    component: ScriptCommandInspectorPanel,
    id: "script-command",
    selectionKinds: ["script.command"],
    title: "Script Command",
  }),
  defineInspectorRoute({
    component: ScriptCommandInspectorPanel,
    id: "script-incomplete",
    selectionKinds: ["script.incomplete"],
    title: "Incomplete Script Call",
  }),
  defineInspectorRoute({
    component: ScriptCommandInspectorPanel,
    id: "script-constant",
    selectionKinds: ["script.constant"],
    title: "Script Constant",
  }),
  defineInspectorRoute({
    component: ScriptCommandInspectorPanel,
    id: "script-cell",
    selectionKinds: ["script.cell"],
    title: "Script Cell",
  }),
  defineInspectorRoute({
    component: ScriptCommandInspectorPanel,
    id: "script-document",
    selectionKinds: ["script.document"],
    title: "Script Document",
  }),
];
