"use client";

import { Moon, Sun } from "lucide-react";

import { useTheme } from "@/design/theme/ThemeProvider";
import { useActiveAnalyzeSessionTab } from "@/kernel/layout/analyzeSessionTabs";
import { AppMenuBar } from "@/kernel/layout/AppMenuBar";
import { useHomeViewOpen } from "@/kernel/layout/homeView";
import { useProjectDocumentSnapshot } from "@/kernel/persistence/ProjectDocumentStatus";
import { useSessionCollection } from "@/kernel/resources/useSessionCollection";
import { useSessionResourceIdentity } from "@/kernel/resources/useSessionStatus";
import { useSavedRunSelection } from "@/kernel/saved-results/useSavedRun";
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from "@/shared/ui/Tooltip";

export function HomeHeaderThemeToggle() {
  const { theme, setTheme } = useTheme();
  const isDark = theme === "dark";
  const nextTheme = isDark ? "light" : "dark";
  const actionLabel = isDark
    ? "Switch to light theme (Catppuccin Latte)"
    : "Switch to dark theme (Catppuccin Mocha)";

  return (
    <TooltipProvider delayDuration={250}>
      <Tooltip>
        <TooltipTrigger asChild>
          <button
            aria-label={actionLabel}
            className="fm-header__theme-toggle"
            data-action="toggle-home-theme"
            data-theme-mode={theme}
            onClick={() => setTheme(nextTheme)}
            type="button"
          >
            {isDark ? (
              <Sun aria-hidden="true" size={14} />
            ) : (
              <Moon aria-hidden="true" size={14} />
            )}
            <span aria-hidden="true" className="fm-header__theme-toggle-label">
              {isDark ? "Light" : "Dark"}
            </span>
          </button>
        </TooltipTrigger>
        <TooltipContent side="bottom">{actionLabel}</TooltipContent>
      </Tooltip>
    </TooltipProvider>
  );
}

export default function AppMenuModule() {
  const savedRun = useSavedRunSelection();
  const activeAnalyzeTab = useActiveAnalyzeSessionTab();
  const sessions = useSessionCollection();
  const identity = useSessionResourceIdentity();
  const project = useProjectDocumentSnapshot();
  const homeOpen = useHomeViewOpen();

  const hasLiveSession = sessions.state === "ready" && Boolean(identity);
  const showLiveMenuBar = !savedRun && !activeAnalyzeTab && hasLiveSession;
  const hasNoSessionWorkspace =
    project.state === "ready" || activeAnalyzeTab !== null || Boolean(savedRun);
  const homeVisible = showLiveMenuBar ? homeOpen : !hasNoSessionWorkspace || homeOpen;

  return (
    <div
      className="fm-header-shell"
      data-home-header={homeVisible ? "true" : undefined}
    >
      <AppMenuBar />
      {homeVisible ? <HomeHeaderThemeToggle /> : null}
    </div>
  );
}
