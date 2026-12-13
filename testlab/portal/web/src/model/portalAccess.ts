import type { ScenarioDetailRecord } from "@testlab/contracts";
import type { AuthStatusResponse } from "../api/client";

export function portalReadOnly(auth: AuthStatusResponse | null): boolean {
  return (auth?.rbac_role ?? auth?.user?.rbac_role) === "viewer";
}

// Only the Hub has the full execution and qualification history. It checks again on DELETE.
export function canDeleteScenario(auth: AuthStatusResponse | null, scenario: ScenarioDetailRecord): boolean {
  return Boolean(auth?.is_admin) && !portalReadOnly(auth) &&
    !scenario.catalog_managed && scenario.catalog_tier === "exploratory" &&
    !scenario.active_version_id &&
    !scenario.versions.some(version => version.qualification_status === "qualified");
}
