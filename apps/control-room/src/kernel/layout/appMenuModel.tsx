import {
  ArrowLeftRight,
  BookOpen,
  Box,
  Check,
  Columns2,
  Command,
  Compass,
  Cpu,
  Database,
  Download,
  FileCode2,
  FilePlus2,
  Gauge,
  HelpCircle,
  LayoutDashboard,
  Layers3,
  ListChecks,
  Maximize2,
  Monitor,
  Moon,
  Pause,
  Play,
  Redo2,
  RotateCcw,
  Rows2,
  Save,
  Search,
  Server,
  Settings,
  SkipForward,
  Square,
  Sun,
  TerminalSquare,
  Timer,
  Undo2,
  Upload,
  X,
} from "lucide-react";
import type { ReactNode } from "react";

export interface AppMenuNode {
  checkable?: boolean;
  disabled?: boolean;
  icon?: ReactNode;
  id: string;
  label: string;
  shortcut?: string;
  children?: AppMenuNode[];
}

export interface HeaderQuickAction {
  disabled?: boolean;
  icon: ReactNode;
  id: string;
  label: string;
}

const HIDDEN_PLACEHOLDER_COMMAND_IDS = new Set([
  "workspace.preferences",
  "workspace.docs",
  "workspace.about",
  "workspace.view-2d",
  "execution.fdm-cpu",
  "execution.fdm-gpu",
  "execution.fem-cpu",
  "workspace.diagnostics",
  "workspace.api-console",
]);

function hidePlaceholderMenuNodes(nodes: AppMenuNode[]): AppMenuNode[] {
  return nodes.flatMap((node) => {
    if (HIDDEN_PLACEHOLDER_COMMAND_IDS.has(node.id)) return [];

    if (!node.children) return [node];

    const children = hidePlaceholderMenuNodes(node.children);
    if (children.length === 0) return [];

    return [{ ...node, children }];
  });
}

const MAIN_MENU_DEFINITIONS: AppMenuNode[] = [
  {
    id: "file",
    label: "File",
    children: [
      { id: "workspace.new-problem", label: "New Problem", icon: <FilePlus2 size={14} />, shortcut: "Ctrl+N" },
      { id: "workspace.new-project", label: "New Project", icon: <FilePlus2 size={14} />, shortcut: "Ctrl+Shift+N" },
      { id: "workspace.open-project", label: "Open Project", icon: <Upload size={14} />, shortcut: "Ctrl+O" },
      { id: "study.import-state", label: "Restore Runtime State", icon: <Upload size={14} />, shortcut: "Ctrl+Shift+O" },
      { id: "workspace.save-project", label: "Save Project", icon: <Save size={14} />, shortcut: "Ctrl+S" },
      { id: "workspace.save-project-as", label: "Save Project As…", icon: <Save size={14} />, shortcut: "Ctrl+Shift+S" },
      { id: "study.export-state", label: "Save Workspace with Results…", icon: <Save size={14} /> },
      { id: "study.export-without-results", label: "Save without Results…", icon: <Save size={14} /> },
      { id: "workspace.close-project", label: "Close Project", icon: <X size={14} />, shortcut: "Ctrl+W" },
      { id: "workspace.export-python", label: "Save canonical copy as…", icon: <FileCode2 size={14} /> },
      {
        id: "file.export",
        label: "Export",
        children: [
          { id: "viewport-3d.export-model", label: "3D model…", icon: <Download size={14} /> },
        ],
      },
    ],
  },
  {
    id: "edit",
    label: "Edit",
    children: [
      { id: "workspace.apply-inspector", label: "Apply Inspector Changes", icon: <Check size={14} />, shortcut: "Ctrl+Shift+Enter" },
      { id: "workspace.reset-inspector", label: "Reset Inspector Changes", icon: <RotateCcw size={14} /> },
      { id: "workspace.undo", label: "Undo", icon: <Undo2 size={14} />, shortcut: "Ctrl+Z" },
      { id: "workspace.redo", label: "Redo", icon: <Redo2 size={14} />, shortcut: "Ctrl+Y" },
      { id: "workspace.command-palette", label: "Command Palette", icon: <Command size={14} />, shortcut: "Ctrl+Shift+P" },
    ],
  },
  {
    id: "view",
    label: "View",
    children: [
      { id: "workspace.view-3d", label: "3D Workspace", icon: <Box size={14} />, shortcut: "1" },
      { id: "workspace.view-2d", label: "2D Slice Workspace", icon: <LayoutDashboard size={14} />, shortcut: "2" },
      {
        id: "view.split",
        label: "Split View",
        icon: <Columns2 size={14} />,
        children: [
          { id: "workspace.split-beside", label: "Split Right", icon: <Columns2 size={14} />, checkable: true },
          { id: "workspace.split-below", label: "Split Down", icon: <Rows2 size={14} />, checkable: true },
          { id: "workspace.split-swap", label: "Swap Split Panes", icon: <ArrowLeftRight size={14} />, checkable: true },
          { id: "workspace.split-flip", label: "Flip Split Orientation", icon: <RotateCcw size={14} /> },
          { id: "workspace.split-close", label: "Close Split View", icon: <X size={14} /> },
        ],
      },
      {
        id: "workspace.fullscreen-toggle",
        label: "Full Screen Mode",
        icon: <Maximize2 size={14} />,
        shortcut: "Alt+Shift+F",
        checkable: true,
      },
      {
        id: "panels",
        label: "Panels",
        children: [
          { id: "panels:explorer:toggle", label: "Explorer" },
          { id: "panels:inspector:toggle", label: "Inspector" },
          { id: "panels:footer:toggle", label: "Bottom Dock" },
        ],
      },
      {
        id: "view.theme",
        label: "Color Theme",
        icon: <Monitor size={14} />,
        children: [
          { id: "theme.light", label: "Light", icon: <Sun size={14} />, checkable: true },
          { id: "theme.system", label: "System", icon: <Monitor size={14} />, checkable: true },
          { id: "theme.dark", label: "Dark", icon: <Moon size={14} />, checkable: true },
        ],
      },
      { id: "workspace.visualization-settings", label: "Visualization Settings" },
    ],
  },
  {
    id: "simulation",
    label: "Simulation",
    children: [
      { id: "tools.readiness-helper", label: "Readiness & Mesh Helper", icon: <Compass size={14} /> },
      { id: "study.prepare-live", label: "Prepare Live Study", icon: <Layers3 size={14} /> },
      { id: "study.run", label: "Compute Study", icon: <Play size={14} />, shortcut: "F5" },
      { id: "study.pause", label: "Pause", icon: <Pause size={14} /> },
      { id: "study.resume", label: "Resume", icon: <Play size={14} /> },
      { id: "study.stop", label: "Stop", icon: <Square size={14} /> },
      { id: "study.skip", label: "Skip Stage", icon: <SkipForward size={14} /> },
      {
        id: "simulation.compute-engine",
        label: "Compute Engine…",
        icon: <Server size={14} />,
        shortcut: "Ctrl+Shift+E",
      },
      {
        id: "execution",
        label: "Execution Target",
        icon: <Cpu size={14} />,
        children: [
          { id: "execution.fdm-cpu", label: "FDM CPU" },
          { id: "execution.fdm-gpu", label: "FDM GPU" },
          { id: "execution.fem-cpu", label: "FEM CPU" },
        ],
      },
    ],
  },
  {
    id: "tools",
    label: "Tools",
    children: [
      { id: "tools.thread-manager", label: "Diagnostic Recorder", icon: <Cpu size={14} /> },
      { id: "tools.material-library", label: "Material database", icon: <BookOpen size={14} /> },
      { id: "tools.data-preview", label: "Data Preview", icon: <Database size={14} /> },
      { id: "tools.limits-and-budgets", label: "Limits & Budgets", icon: <Settings size={14} /> },
      { id: "tools.communication", label: "Communication", icon: <Settings size={14} /> },
      { id: "diagnostics.toggle-solver-profiler", label: "Solver Profiler", icon: <Timer size={14} />, checkable: true },
      { id: "workspace.diagnostics", label: "Diagnostics", icon: <Gauge size={14} /> },
      { id: "workspace.api-console", label: "API Console", icon: <TerminalSquare size={14} /> },
      { id: "workspace.script-view", label: "Script View", icon: <FileCode2 size={14} /> },
      { id: "tools.registry-inspector", label: "Visualization Registry", icon: <ListChecks size={14} /> },
    ],
  },
  {
    id: "help",
    label: "Help",
    children: [
      { id: "workspace.search-docs", label: "Search Docs", icon: <Search size={14} /> },
      { id: "workspace.reference", label: "Reference", icon: <BookOpen size={14} /> },
      { id: "workspace.about-help", label: "About", icon: <HelpCircle size={14} /> },
    ],
  },
];

const QUICK_ACTION_DEFINITIONS: HeaderQuickAction[] = [
  { id: "workspace.save-project", label: "Save Project", icon: <Save size={14} /> },
  { id: "workspace.apply-inspector", label: "Apply Inspector", icon: <Check size={14} /> },
  { id: "workspace.undo", label: "Undo", icon: <Undo2 size={14} /> },
  { id: "workspace.redo", label: "Redo", icon: <Redo2 size={14} /> },
];

export const MAIN_MENUS: AppMenuNode[] = hidePlaceholderMenuNodes(
  MAIN_MENU_DEFINITIONS,
);

export const QUICK_ACTIONS: HeaderQuickAction[] = QUICK_ACTION_DEFINITIONS.filter(
  (action) => !HIDDEN_PLACEHOLDER_COMMAND_IDS.has(action.id),
);

export const RUN_CONTROLS: HeaderQuickAction[] = [
  { id: "study.run", label: "Compute Study", icon: <Play size={12} fill="currentColor" /> },
  { id: "study.pause", label: "Pause", icon: <Pause size={12} fill="currentColor" /> },
  { id: "study.stop", label: "Stop", icon: <Square size={12} fill="currentColor" /> },
  { id: "study.skip", label: "Skip", icon: <SkipForward size={12} /> },
];
