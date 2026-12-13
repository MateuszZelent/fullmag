import type { Frame, Locator, Page } from "@playwright/test";
import type { SemanticTargetLocator } from "@testlab/contracts";

export type LocatorDescriptor =
  | {
      readonly kind: "css";
      readonly strategy: "action_id" | "command_id" | "css_fallback";
      readonly selector: string;
      readonly scope?: string;
      readonly warningReason?: string;
    }
  | {
      readonly kind: "scene_node";
      readonly strategy: "scene_node";
      readonly selector: string;
      readonly nodeId?: string;
      readonly label?: string;
      readonly nodeKind?: string;
      readonly path?: readonly string[];
      readonly scope?: string;
    }
  | {
      readonly kind: "testid";
      readonly strategy: "scoped_testid";
      readonly testid: string;
      readonly slot?: string;
      readonly scope?: string;
    }
  | {
      readonly kind: "role";
      readonly strategy: "aria_role";
      readonly role: string;
      readonly namePattern?: string | RegExp;
      readonly exact?: boolean;
      readonly scope?: string;
    }
  | {
      readonly kind: "label";
      readonly strategy: "form_label";
      readonly label: string;
      readonly exact?: boolean;
      readonly scope?: string;
    };

export function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

export function quoteCssAttributeValue(value: string): string {
  const escaped = value.replace(/\\/g, "\\\\").replace(/"/g, '\\"');
  return `"${escaped}"`;
}

/**
 * Normalizes stage scope selectors so `#fm-inspector` transparently matches both
 * `id="fm-inspector"` and Control Room's `<section class="fm-inspector">` landmark.
 */
export function normalizeScopeSelector(scope?: string): string | undefined {
  if (typeof scope !== "string") {
    return undefined;
  }
  const trimmed = scope.trim();
  if (!trimmed) {
    return undefined;
  }
  if (trimmed === "#fm-inspector") {
    return "#fm-inspector, .fm-inspector";
  }
  return trimmed;
}

function buildSceneNodeKindSelector(nodeKind?: string, extraAttr = ""): string {
  if (nodeKind && nodeKind.trim().length > 0) {
    const trimmedKind = nodeKind.trim();
    const quoted = quoteCssAttributeValue(trimmedKind);
    const childAspectExclusion =
      trimmedKind === "object"
        ? ':not([data-node-id$=":visualization"]):not([data-node-id$=":mesh"]):not([data-node-id$=":regions"])'
        : "";
    return `[data-node-id*=${quoted}]${childAspectExclusion}${extraAttr}, [data-node-kind=${quoted}]${extraAttr}`;
  }
  return extraAttr
    ? `[data-node-id]${extraAttr}, [role="treeitem"]${extraAttr}`
    : '[data-node-id], [role="treeitem"]';
}

export function buildLocatorDescriptor(locator: SemanticTargetLocator): LocatorDescriptor {
  const scope = normalizeScopeSelector(locator.scope);

  switch (locator.strategy) {
    case "action_id": {
      const actionId = locator.action_id.trim();
      if (!actionId) {
        throw new Error("Invalid action_id locator: action_id must be non-empty.");
      }
      return {
        kind: "css",
        strategy: "action_id",
        selector: `[data-action-id=${quoteCssAttributeValue(actionId)}]`,
        ...(scope ? { scope } : {}),
      };
    }

    case "command_id": {
      const commandId = locator.command_id.trim();
      if (!commandId) {
        throw new Error("Invalid command_id locator: command_id must be non-empty.");
      }
      return {
        kind: "css",
        strategy: "command_id",
        selector: `[data-command-id=${quoteCssAttributeValue(commandId)}]`,
        ...(scope ? { scope } : {}),
      };
    }

    case "scene_node": {
      const nodeId = locator.node_id?.trim() || undefined;
      const pathLeaf =
        locator.path && locator.path.length > 0
          ? locator.path[locator.path.length - 1]?.trim() || undefined
          : undefined;
      const label = locator.label?.trim() || pathLeaf;
      const nodeKind = locator.node_kind?.trim() || undefined;

      if (!nodeId && !label) {
        throw new Error(
          "Invalid scene_node locator: expected non-empty node_id, label, or path.",
        );
      }

      const selector = nodeId
        ? `[data-node-id=${quoteCssAttributeValue(nodeId)}]`
        : buildSceneNodeKindSelector(nodeKind);

      return {
        kind: "scene_node",
        strategy: "scene_node",
        selector,
        ...(nodeId ? { nodeId } : {}),
        ...(label ? { label } : {}),
        ...(nodeKind ? { nodeKind } : {}),
        ...(locator.path && locator.path.length > 0 ? { path: [...locator.path] } : {}),
        ...(scope ? { scope } : {}),
      };
    }

    case "scoped_testid": {
      const testid = locator.testid.trim();
      if (!testid) {
        throw new Error("Invalid scoped_testid locator: testid must be non-empty.");
      }
      const slot = locator.slot?.trim() || undefined;
      return {
        kind: "testid",
        strategy: "scoped_testid",
        testid,
        ...(slot ? { slot } : {}),
        ...(scope ? { scope } : {}),
      };
    }

    case "aria_role": {
      const role = locator.role.trim();
      if (!role) {
        throw new Error("Invalid aria_role locator: role must be non-empty.");
      }
      const rawName = locator.name?.trim();
      let namePattern: string | RegExp | undefined;
      if (rawName !== undefined && rawName.length > 0) {
        if (role === "menuitem" && locator.exact !== true) {
          // Radix UI menus concatenate trailing shortcut hints directly onto accessible names
          // (e.g. "New ProjectCtrl+Shift+N"), so match the command label prefix cleanly.
          namePattern = new RegExp(`^${escapeRegExp(rawName)}`);
        } else {
          namePattern = rawName;
        }
      }
      return {
        kind: "role",
        strategy: "aria_role",
        role,
        ...(namePattern !== undefined ? { namePattern } : {}),
        ...(typeof locator.exact === "boolean" ? { exact: locator.exact } : {}),
        ...(scope ? { scope } : {}),
      };
    }

    case "form_label": {
      const label = locator.label.trim();
      if (!label) {
        throw new Error("Invalid form_label locator: label must be non-empty.");
      }
      return {
        kind: "label",
        strategy: "form_label",
        label,
        ...(typeof locator.exact === "boolean" ? { exact: locator.exact } : {}),
        ...(scope ? { scope } : {}),
      };
    }

    case "css_fallback": {
      const selector = locator.selector.trim();
      if (!selector) {
        throw new Error("Invalid css_fallback locator: selector must be non-empty.");
      }
      const warningReason = locator.warning_reason?.trim() || undefined;
      return {
        kind: "css",
        strategy: "css_fallback",
        selector,
        ...(scope ? { scope } : {}),
        ...(warningReason ? { warningReason } : {}),
      };
    }
  }
}

function buildSceneNodeLabelLocator(
  container: Page | Frame | Locator,
  label: string,
  nodeKind?: string,
): Locator {
  const quotedLabel = quoteCssAttributeValue(label);
  const ariaSelector = buildSceneNodeKindSelector(nodeKind, `[aria-label=${quotedLabel}]`);
  const textFiltered = container
    .locator(buildSceneNodeKindSelector(nodeKind))
    .filter({ hasText: new RegExp(`^\\s*${escapeRegExp(label)}\\s*$`) });
  return container.locator(ariaSelector).or(textFiltered);
}

export function resolveSemanticLocator(
  root: Page | Frame,
  locator: SemanticTargetLocator,
): Locator {
  const desc = buildLocatorDescriptor(locator);
  const container: Page | Frame | Locator = desc.scope ? root.locator(desc.scope) : root;

  switch (desc.kind) {
    case "css": {
      return container.locator(desc.selector);
    }

    case "testid": {
      if (desc.slot) {
        const quotedSlot = quoteCssAttributeValue(desc.slot);
        const quotedTestId = quoteCssAttributeValue(desc.testid);
        return container
          .locator(`[data-slot=${quotedSlot}]`)
          .getByTestId(desc.testid)
          .or(container.locator(`[data-testid=${quotedTestId}][data-slot=${quotedSlot}]`));
      }
      return container.getByTestId(desc.testid);
    }

    case "role": {
      const roleArg = desc.role as Parameters<Page["getByRole"]>[0];
      if (desc.namePattern === undefined) {
        return container.getByRole(roleArg);
      }
      if (desc.namePattern instanceof RegExp) {
        return container.getByRole(roleArg, { name: desc.namePattern });
      }
      return container.getByRole(roleArg, {
        name: desc.namePattern,
        ...(typeof desc.exact === "boolean" ? { exact: desc.exact } : {}),
      });
    }

    case "label": {
      return container.getByLabel(
        desc.label,
        typeof desc.exact === "boolean" ? { exact: desc.exact } : undefined,
      );
    }

    case "scene_node": {
      if (desc.nodeId && desc.label) {
        const quotedId = quoteCssAttributeValue(desc.nodeId);
        const byNodeId = container.locator(`[data-node-id=${quotedId}]`);
        // Guard label fallback with :not(:has([data-node-id=...])) so `byNodeId` holds strict
        // priority when present in DOM without Playwright Locator.or() matching earlier siblings.
        const fallbackContainer = desc.scope
          ? root.locator(`:is(${desc.scope}):not(:has([data-node-id=${quotedId}]))`)
          : root.locator(`:root:not(:has([data-node-id=${quotedId}]))`);
        const byLabelFallback = buildSceneNodeLabelLocator(
          fallbackContainer,
          desc.label,
          desc.nodeKind,
        );
        return byNodeId.or(byLabelFallback);
      }

      if (desc.nodeId) {
        return container.locator(`[data-node-id=${quoteCssAttributeValue(desc.nodeId)}]`);
      }

      return buildSceneNodeLabelLocator(container, desc.label!, desc.nodeKind);
    }
  }
}
