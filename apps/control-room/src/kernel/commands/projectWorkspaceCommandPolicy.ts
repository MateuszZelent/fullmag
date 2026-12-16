// Runtime-free commands allowed without a confirmed available session.
// The start.* ids mirror START_COMMANDS in the start-screen module; the kernel
// cannot import module internals, so a module test keeps the two in step.
const PROJECT_WORKSPACE_COMMAND_IDS = new Set([
  "workspace.new-project",
  "workspace.open-project",
  "workspace.open-results-folder",
  "workspace.save-project",
  "workspace.save-project-as",
  "workspace.close-project",
  "workspace.home",
  "workspace.return-to-workspace",
  "workspace.new-problem",
  "workspace.theme-toggle",
  "view.theme", // Menu container for Color Theme options.
  "theme.light",
  "theme.system",
  "theme.dark",
  "workspace.fullscreen-toggle",
  "workspace.command-palette",
  "simulation.compute-engine",
  "panels:explorer:toggle",
  "panels:inspector:toggle",
  "explorer.open-session-files",
  "panels", // Menu container; it is not an executable command.
  "start.section.home",
  "start.section.templates",
  "start.section.import",
  "start.section.analyze",
  "start.section.microlab",
  "start.section.learn",
  "start.section.docs",
  "workspace.search-docs",
  "workspace.reference",
  "workspace.about-help",
  "start.open-recent",
  "start.section.settings",
  "start.section.about",
  "start.templates",
  "start.import",
  "start.analyze",
  "start.new-fdm",
  "start.new-fem",
  "start.browse",
  "start.open-script",
  "start.connect-remote",
  "start.search",
  "start.rebuild-index",
  "start.open-selected",
  "start.pin-selected",
  "start.remove-selected",
]);

export function isProjectWorkspaceCommand(commandId: string): boolean {
  return PROJECT_WORKSPACE_COMMAND_IDS.has(commandId);
}
