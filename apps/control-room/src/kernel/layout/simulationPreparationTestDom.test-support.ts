type TestListener = (event: TestEvent) => void;

export class TestEvent {
  bubbles: boolean;
  cancelable = true;
  currentTarget: TestNode | null = null;
  defaultPrevented = false;
  readonly key?: string;
  readonly type: string;
  target: TestNode | null = null;
  private propagationStopped = false;

  constructor(type: string, init: { bubbles?: boolean; key?: string } = {}) {
    this.type = type;
    this.bubbles = init.bubbles ?? false;
    this.key = init.key;
  }

  preventDefault(): void {
    this.defaultPrevented = true;
  }

  stopPropagation(): void {
    this.propagationStopped = true;
  }

  isPropagationStopped(): boolean {
    return this.propagationStopped;
  }
}

export class TestNode {
  readonly childNodes: TestNode[] = [];
  ownerDocument: TestDocument;
  parentNode: TestNode | null = null;
  readonly nodeType: number;
  readonly nodeName: string;
  nodeValue: string | null = null;
  private readonly listeners = new Map<
    string,
    { capture: TestListener[]; bubble: TestListener[] }
  >();

  constructor(ownerDocument: TestDocument, nodeType: number, nodeName: string) {
    this.ownerDocument = ownerDocument;
    this.nodeType = nodeType;
    this.nodeName = nodeName;
  }

  get firstChild(): TestNode | null {
    return this.childNodes[0] ?? null;
  }

  get parentElement(): TestElement | null {
    return this.parentNode instanceof TestElement ? this.parentNode : null;
  }

  get nextSibling(): TestNode | null {
    if (!this.parentNode) return null;
    const index = this.parentNode.childNodes.indexOf(this);
    return this.parentNode.childNodes[index + 1] ?? null;
  }

  get textContent(): string {
    if (this.nodeType === 3) return this.nodeValue ?? "";
    return this.childNodes.map((child) => child.textContent).join("");
  }

  set textContent(value: string) {
    for (const child of this.childNodes) child.parentNode = null;
    this.childNodes.length = 0;
    if (value) this.appendChild(this.ownerDocument.createTextNode(value));
  }

  appendChild<T extends TestNode>(child: T): T {
    child.parentNode?.removeChild(child);
    child.parentNode = this;
    this.childNodes.push(child);
    return child;
  }

  insertBefore<T extends TestNode>(child: T, before: TestNode | null): T {
    if (!before) return this.appendChild(child);
    child.parentNode?.removeChild(child);
    const index = this.childNodes.indexOf(before);
    child.parentNode = this;
    this.childNodes.splice(index < 0 ? this.childNodes.length : index, 0, child);
    return child;
  }

  removeChild<T extends TestNode>(child: T): T {
    const index = this.childNodes.indexOf(child);
    if (index >= 0) this.childNodes.splice(index, 1);
    child.parentNode = null;
    return child;
  }

  contains(candidate: TestNode | null): boolean {
    let current = candidate;
    while (current) {
      if (current === this) return true;
      current = current.parentNode;
    }
    return false;
  }

  addEventListener(
    type: string,
    listener: TestListener,
    options?: boolean | { capture?: boolean },
  ): void {
    const phase =
      options === true || (typeof options === "object" && options.capture)
        ? "capture"
        : "bubble";
    const listeners = this.listeners.get(type) ?? { capture: [], bubble: [] };
    listeners[phase].push(listener);
    this.listeners.set(type, listeners);
  }

  removeEventListener(type: string, listener: TestListener): void {
    const listeners = this.listeners.get(type);
    if (!listeners) return;
    listeners.capture = listeners.capture.filter((item) => item !== listener);
    listeners.bubble = listeners.bubble.filter((item) => item !== listener);
  }

  dispatchEvent(event: TestEvent): boolean {
    if (!event.target) event.target = this;
    const path: TestNode[] = [this];
    let parent = this.parentNode;
    while (parent) {
      path.push(parent);
      parent = parent.parentNode;
    }
    for (const node of [...path].reverse()) {
      node.invoke(event, "capture");
      if (event.isPropagationStopped()) return !event.defaultPrevented;
    }
    for (const node of path) {
      node.invoke(event, "bubble");
      if (event.isPropagationStopped() || !event.bubbles) break;
    }
    return !event.defaultPrevented;
  }

  private invoke(event: TestEvent, phase: "capture" | "bubble"): void {
    event.currentTarget = this;
    for (const listener of this.listeners.get(event.type)?.[phase] ?? []) {
      listener.call(this, event);
    }
  }
}

type TestAttribute = {
  readonly name: string;
  readonly value: string;
};

/**
 * Minimal NamedNodeMap surface required by React's hydration reconciler.
 * The map API remains available to the test DOM, while numeric properties
 * mirror browser `element.attributes[index]` entries.
 */
class TestNamedNodeMap extends Map<string, string> {
  get length(): number {
    return this.size;
  }

  override set(name: string, value: string): this {
    const result = super.set(name, value);
    this.syncIndexedEntries();
    return result;
  }

  override delete(name: string): boolean {
    const deleted = super.delete(name);
    if (deleted) this.syncIndexedEntries();
    return deleted;
  }

  private syncIndexedEntries(): void {
    const indexed = this as unknown as Record<string, unknown>;
    const entries = Array.from(this.entries());
    for (let index = 0; index < entries.length; index += 1) {
      const [name, value] = entries[index]!;
      indexed[String(index)] = { name, value } satisfies TestAttribute;
    }
    for (let index = entries.length; indexed[String(index)] !== undefined; index += 1) {
      delete indexed[String(index)];
    }
  }
}

export class TestElement extends TestNode {
  readonly attributes = new TestNamedNodeMap();
  /** Reflect data-* attributes for components that read HTMLElement.dataset. */
  readonly dataset: Record<string, string> = Object.create(null) as Record<string, string>;
  clientHeight = 0;
  clientWidth = 0;
  readonly namespaceURI: string;
  offsetHeight = 0;
  offsetWidth = 0;
  scrollHeight = 0;
  scrollLeft = 0;
  scrollTop = 0;
  scrollWidth = 0;
  readonly style: Record<string, string> & {
    removeProperty: (name: string) => void;
    setProperty: (name: string, value: string) => void;
  };
  readonly tagName: string;
  private controlValue = "";
  inputMode = "";

  private optionSelected = false;

  get className(): string {
    return this.getAttribute("class") ?? "";
  }

  set className(value: string) {
    this.setAttribute("class", value);
  }

  get selected(): boolean {
    return this.optionSelected;
  }

  set selected(value: boolean) {
    this.optionSelected = Boolean(value);
    let select = this.parentNode;
    while (select instanceof TestElement && select.tagName === "OPTGROUP") select = select.parentNode;
    if (this.optionSelected && select instanceof TestElement
      && select.tagName === "SELECT" && !select.hasAttribute("multiple")) {
      for (const option of select.options) {
        if (option !== this) option.optionSelected = false;
      }
    }
  }

  get value(): string {
    if (this.tagName === "OPTION") return this.getAttribute("value") ?? this.textContent;
    if (this.tagName === "SELECT") return this.options.find((option) => option.selected)?.value ?? "";
    return this.controlValue;
  }

  set value(value: string) {
    if (this.tagName === "SELECT") {
      let matched = false;
      for (const option of this.options) {
        option.selected = !matched && option.value === String(value);
        matched ||= option.selected;
      }
    } else {
      this.controlValue = String(value);
    }
  }

  get innerHTML(): string {
    return this.childNodes.map(serializeTestNode).join("");
  }

  set innerHTML(markup: string) {
    for (const child of this.childNodes) child.parentNode = null;
    this.childNodes.length = 0;
    const stack: TestElement[] = [this];
    for (const token of markup.match(/<!--[\s\S]*?-->|<[^>]+>|[^<]+/g) ?? []) {
      if (token.startsWith("<!--")) {
        stack.at(-1)?.appendChild(this.ownerDocument.createComment(token.slice(4, -3)));
      } else if (token.startsWith("</")) {
        if (stack.length > 1) stack.pop();
      } else if (token.startsWith("<")) {
        const match = /^<([\w:-]+)([^>]*)>$/.exec(token);
        if (!match) continue;
        const [, tagName, rawAttributes] = match;
        const parent = stack.at(-1);
        const inSvg = tagName.toLowerCase() === "svg" || parent?.namespaceURI === SVG_NAMESPACE;
        const element = inSvg
          ? this.ownerDocument.createElementNS(SVG_NAMESPACE, tagName)
          : this.ownerDocument.createElement(tagName);
        for (const attribute of rawAttributes.matchAll(/([^\s=/>]+)(?:=(?:"([^"]*)"|'([^']*)'|([^\s"'>]+)))?/g)) {
          const [, name, doubleQuoted, singleQuoted, bare] = attribute;
          if (name) element.setAttribute(name, decodeHtml(doubleQuoted ?? singleQuoted ?? bare ?? ""));
        }
        stack.at(-1)?.appendChild(element);
        if (!token.endsWith("/>") && !isVoidHtmlElement(tagName)) stack.push(element);
      } else {
        stack.at(-1)?.appendChild(this.ownerDocument.createTextNode(decodeHtml(token)));
      }
    }
  }

  get disabled(): boolean {
    return this.attributes.has("disabled");
  }

  get options(): TestElement[] {
    return this.childNodes.flatMap((child) => {
      if (!(child instanceof TestElement)) return [];
      if (child.tagName === "OPTION") return [child];
      return child.tagName === "OPTGROUP" ? child.options : [];
    });
  }

  constructor(
    ownerDocument: TestDocument,
    tagName: string,
    namespaceURI = HTML_NAMESPACE,
  ) {
    super(ownerDocument, 1, tagName.toUpperCase());
    this.tagName = tagName.toUpperCase();
    this.namespaceURI = namespaceURI;
    const style = Object.create(null) as TestElement["style"];
    style.removeProperty = (name: string) => {
      Reflect.deleteProperty(style, name);
    };
    style.setProperty = (name: string, value: string) => {
      style[name] = value;
    };
    this.style = style;
  }

  append(...nodes: Array<TestNode | string>): void {
    for (const node of nodes) {
      this.appendChild(
        typeof node === "string" ? this.ownerDocument.createTextNode(node) : node,
      );
    }
  }

  click(): void {
    const event = new TestEvent("click", { bubbles: true });
    this.dispatchEvent(event);
    if (
      event.defaultPrevented ||
      this.tagName !== "SUMMARY" ||
      !(this.parentNode instanceof TestElement) ||
      this.parentNode.tagName !== "DETAILS"
    ) {
      return;
    }
    if (this.parentNode.hasAttribute("open")) {
      this.parentNode.removeAttribute("open");
    } else {
      this.parentNode.setAttribute("open", "");
    }
  }

  focus(): void {
    this.ownerDocument.activeElement = this;
  }

  getAttribute(name: string): string | null {
    return this.attributes.get(this.normalizeAttributeName(name)) ?? null;
  }

  getAttributeNames(): string[] {
    return Array.from(this.attributes.keys());
  }

  getBoundingClientRect(): DOMRect {
    return {
      bottom: this.clientHeight,
      height: this.clientHeight,
      left: 0,
      right: this.clientWidth,
      top: 0,
      width: this.clientWidth,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    };
  }

  hasAttribute(name: string): boolean {
    return this.attributes.has(this.normalizeAttributeName(name));
  }

  /** Matches tag, class, tag.class, and single-attribute selectors used by this test DOM. */
  matches(selector: string): boolean {
    const normalized = selector.trim();
    const tagClass = /^([A-Za-z_][A-Za-z0-9_-]*)\.([A-Za-z_][A-Za-z0-9_-]*)$/.exec(normalized);
    if (tagClass) return this.matches(tagClass[1]!) && this.matches(`.${tagClass[2]!}`);
    if (/^[A-Za-z_][A-Za-z0-9_-]*$/.test(normalized)) {
      return this.tagName.toLowerCase() === normalized.toLowerCase();
    }
    const className = /^\.([A-Za-z_][A-Za-z0-9_-]*)$/.exec(normalized)?.[1];
    if (className !== undefined) {
      return (this.getAttribute("class") ?? "")
        .split(/\s+/)
        .includes(className);
    }

    const attributeSelector = /^(?:([A-Za-z_][A-Za-z0-9_-]*)|\*)?\[([A-Za-z_][A-Za-z0-9_:-]*)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\]\s]+)))?\]$/.exec(normalized);
    if (attributeSelector) {
      const [, tagName, attributeName, doubleQuoted, singleQuoted, unquoted] = attributeSelector;
      if (tagName && tagName !== "*" && this.tagName.toLowerCase() !== tagName.toLowerCase()) {
        return false;
      }
      const actual = this.getAttribute(attributeName!);
      if (actual === null) return false;
      const expected = doubleQuoted ?? singleQuoted ?? unquoted;
      return expected === undefined || actual === expected;
    }

    return false;
  }

  closest(selector: string): TestElement | null {
    if (this.matches(selector)) return this;
    let candidate: TestNode | null = this.parentNode;
    while (candidate) {
      if (candidate instanceof TestElement && candidate.matches(selector)) return candidate;
      candidate = candidate.parentNode;
    }
    return null;
  }

  querySelector<TElement extends TestElement = TestElement>(
    selector: string,
  ): TElement | null {
    return findElements(this, (element) => element !== this && element.matches(selector))[0] as
      | TElement
      | undefined ?? null;
  }

  querySelectorAll<TElement extends TestElement = TestElement>(
    selector: string,
  ): TElement[] {
    return findElements(
      this,
      (element) => element !== this && element.matches(selector),
    ) as TElement[];
  }

  removeAttribute(name: string): void {
    const normalizedName = this.normalizeAttributeName(name);
    this.attributes.delete(normalizedName);
    const dataKey = datasetKey(normalizedName);
    if (dataKey !== null) delete this.dataset[dataKey];
    if (normalizedName === "inputmode") this.inputMode = "";
  }

  setAttribute(name: string, value: string): void {
    const normalizedName = this.normalizeAttributeName(name);
    const normalizedValue = String(value);
    this.attributes.set(normalizedName, normalizedValue);
    const dataKey = datasetKey(normalizedName);
    if (dataKey !== null) this.dataset[dataKey] = normalizedValue;
    if (normalizedName === "inputmode") this.inputMode = normalizedValue;
  }

  private normalizeAttributeName(name: string): string {
    return this.namespaceURI === SVG_NAMESPACE ? name : name.toLowerCase();
  }
}

class TestDocumentFragment extends TestNode {
  constructor(ownerDocument: TestDocument) {
    super(ownerDocument, 11, "#document-fragment");
  }
}

const HTML_NAMESPACE = "http://www.w3.org/1999/xhtml";
const SVG_NAMESPACE = "http://www.w3.org/2000/svg";

function datasetKey(attributeName: string): string | null {
  if (!attributeName.startsWith("data-") || attributeName.length === 5) return null;
  return attributeName.slice(5).replace(/-([a-z])/g, (_match, letter: string) => letter.toUpperCase());
}

const VOID_HTML_ELEMENTS = new Set(["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"]);

function isVoidHtmlElement(tagName: string): boolean {
  return VOID_HTML_ELEMENTS.has(tagName.toLowerCase());
}

function decodeHtml(value: string): string {
  return value
    .replaceAll("&quot;", '"')
    .replaceAll("&#x27;", "'")
    .replaceAll("&amp;", "&")
    .replaceAll("&lt;", "<")
    .replaceAll("&gt;", ">");
}

function serializeTestNode(node: TestNode): string {
  if (node.nodeType === 3) return node.nodeValue ?? "";
  if (node.nodeType === 8) return `<!--${node.nodeValue ?? ""}-->`;
  if (!(node instanceof TestElement)) return "";
  const attributes = Array.from(node.attributes.entries())
    .map(([name, value]) => ` ${name}="${value}"`)
    .join("");
  if (isVoidHtmlElement(node.tagName)) return `<${node.tagName.toLowerCase()}${attributes}>`;
  return `<${node.tagName.toLowerCase()}${attributes}>${node.childNodes.map(serializeTestNode).join("")}</${node.tagName.toLowerCase()}>`;
}

export class TestHTMLOptionElement extends TestElement {
  private selectedness = false;
  private selectednessIsDirty = false;

  override get value(): string {
    const attribute = this.getAttribute("value");
    if (attribute !== null) return attribute;
    return this.textContent
      .replace(/[\t\n\f\r ]+/g, " ")
      .replace(/^[\t\n\f\r ]+|[\t\n\f\r ]+$/g, "");
  }

  override set value(value: string) {
    this.setAttribute("value", String(value));
  }

  get selected(): boolean {
    return this.selectedness;
  }

  set selected(value: boolean) {
    const select = this.nearestSelect();
    if (select) select._setOptionSelected(this, Boolean(value));
    else this.setSelectednessFromSelect(Boolean(value), true);
  }

  get defaultSelected(): boolean {
    return this.hasAttribute("selected");
  }

  set defaultSelected(value: boolean) {
    if (value) this.setAttribute("selected", "");
    else this.removeAttribute("selected");
  }

  override get disabled(): boolean {
    if (super.disabled) return true;
    let ancestor = this.parentNode;
    while (ancestor && !(ancestor instanceof TestHTMLSelectElement)) {
      if (ancestor instanceof TestElement && ancestor.tagName === "OPTGROUP" && ancestor.disabled) {
        return true;
      }
      ancestor = ancestor.parentNode;
    }
    return false;
  }

  override setAttribute(name: string, value: string): void {
    const normalizedName = name.toLowerCase();
    const wasPresent = this.hasAttribute(normalizedName);
    super.setAttribute(name, value);
    if (normalizedName === "selected" && !wasPresent && !this.selectednessIsDirty) {
      this.setSelectednessFromSelect(true, false);
      this.nearestSelect()?._resetOptionSelection();
    }
  }

  override removeAttribute(name: string): void {
    const normalizedName = name.toLowerCase();
    const wasPresent = this.hasAttribute(normalizedName);
    super.removeAttribute(name);
    if (normalizedName === "selected" && wasPresent && !this.selectednessIsDirty) {
      this.setSelectednessFromSelect(false, false);
      this.nearestSelect()?._resetOptionSelection();
    }
  }

  setSelectednessFromSelect(value: boolean, markDirty: boolean): void {
    this.selectedness = value;
    if (markDirty) this.selectednessIsDirty = true;
  }

  private nearestSelect(): TestHTMLSelectElement | null {
    let ancestor = this.parentNode;
    while (ancestor) {
      if (ancestor instanceof TestHTMLSelectElement) return ancestor;
      ancestor = ancestor.parentNode;
    }
    return null;
  }
}

/** Keep form association checks distinct from generic HTMLElement checks. */
export class TestHTMLFormElement extends TestElement {}

/**
 * Model the select/option value and selectedness IDL used by React DOM and
 * Radix's hidden form control, without changing TestElement input values.
 */
export class TestHTMLSelectElement extends TestElement {
  private explicitNoSelection = false;

  override get value(): string {
    this.ensureDefaultSelection();
    return this.collectOptions().find((option) => option.selected)?.value ?? "";
  }

  override set value(value: string) {
    const requestedValue = String(value);
    const options = this.collectOptions();
    let firstMatchingOption: TestHTMLOptionElement | undefined;
    for (const option of options) {
      option.setSelectednessFromSelect(false, false);
      if (firstMatchingOption === undefined && option.value === requestedValue) {
        firstMatchingOption = option;
      }
    }
    if (firstMatchingOption) {
      firstMatchingOption.setSelectednessFromSelect(true, true);
      this.explicitNoSelection = false;
    } else {
      this.explicitNoSelection = true;
    }
  }

  override get options(): TestHTMLOptionElement[] {
    this.ensureDefaultSelection();
    return this.collectOptions();
  }

  get selectedIndex(): number {
    this.ensureDefaultSelection();
    return this.collectOptions().findIndex((option) => option.selected);
  }

  set selectedIndex(index: number) {
    const options = this.collectOptions();
    const normalizedIndex = Number(index);
    for (const option of options) option.setSelectednessFromSelect(false, false);
    if (Number.isInteger(normalizedIndex) && options[normalizedIndex]) {
      options[normalizedIndex]!.setSelectednessFromSelect(true, true);
      this.explicitNoSelection = false;
    } else {
      this.explicitNoSelection = true;
    }
  }

  get multiple(): boolean {
    return this.hasAttribute("multiple");
  }

  set multiple(value: boolean) {
    if (value) this.setAttribute("multiple", "");
    else this.removeAttribute("multiple");
  }

  _resetOptionSelection(): void {
    this.explicitNoSelection = false;
    this.applySelectednessSettingAlgorithm();
  }

  _setOptionSelected(option: TestHTMLOptionElement, selected: boolean): void {
    if (selected && !this.multiple) {
      for (const sibling of this.collectOptions()) {
        if (sibling !== option) sibling.setSelectednessFromSelect(false, false);
      }
    }
    option.setSelectednessFromSelect(selected, true);
    this.explicitNoSelection = false;
    this.applySelectednessSettingAlgorithm();
  }

  private collectOptions(): TestHTMLOptionElement[] {
    const options: TestHTMLOptionElement[] = [];
    for (const child of this.childNodes) {
      if (child instanceof TestHTMLOptionElement) {
        options.push(child);
      } else if (child instanceof TestElement && child.tagName === "OPTGROUP") {
        for (const groupChild of child.childNodes) {
          if (groupChild instanceof TestHTMLOptionElement) options.push(groupChild);
        }
      }
    }
    return options;
  }

  private ensureDefaultSelection(): void {
    if (!this.explicitNoSelection) this.applySelectednessSettingAlgorithm();
  }

  private applySelectednessSettingAlgorithm(): void {
    if (this.multiple) return;
    const options = this.collectOptions();
    let firstEnabledOption: TestHTMLOptionElement | undefined;
    let lastSelectedOption: TestHTMLOptionElement | undefined;
    for (const option of options) {
      if (option.selected) {
        lastSelectedOption?.setSelectednessFromSelect(false, false);
        lastSelectedOption = option;
      }
      if (firstEnabledOption === undefined && !option.disabled) firstEnabledOption = option;
    }
    if (lastSelectedOption === undefined && firstEnabledOption && this.displaySize() === 1) {
      firstEnabledOption.setSelectednessFromSelect(true, false);
    }
  }

  private displaySize(): number {
    const size = this.getAttribute("size");
    if (size === null) return this.multiple ? 4 : 1;
    const parsed = /^[\t\n\f\r ]*([0-9]+)/.exec(size)?.[1];
    return parsed === undefined ? (this.multiple ? 4 : 1) : Number(parsed);
  }
}

export class TestDocument extends TestNode {
  activeElement: TestElement | null = null;
  readonly body: TestElement;
  readonly documentElement: TestElement;
  defaultView: Record<string, unknown> | null = null;
  oninput: ((event: TestEvent) => void) | null = null;

  constructor() {
    super(null as unknown as TestDocument, 9, "#document");
    this.ownerDocument = this;
    this.documentElement = new TestElement(this, "html");
    this.body = new TestElement(this, "body");
    this.documentElement.appendChild(this.body);
    this.appendChild(this.documentElement);
  }

  createComment(value: string): TestNode {
    const node = new TestNode(this, 8, "#comment");
    node.nodeValue = value;
    return node;
  }

  createElement(tagName: string): TestElement {
    const normalizedTagName = tagName.toLowerCase();
    if (normalizedTagName === "form") return new TestHTMLFormElement(this, tagName);
    if (normalizedTagName === "select") {
      return new TestHTMLSelectElement(this, tagName);
    }
    if (normalizedTagName === "option") return new TestHTMLOptionElement(this, tagName);
    return new TestElement(this, tagName);
  }

  createElementNS(namespace: string, tagName: string): TestElement {
    return new TestElement(this, tagName, namespace);
  }

  createTextNode(value: string): TestNode {
    const node = new TestNode(this, 3, "#text");
    node.nodeValue = value;
    return node;
  }
}

export function findElement(
  root: TestNode,
  predicate: (element: TestElement) => boolean,
  description: string,
): TestElement {
  const element = findElements(root, predicate)[0];
  if (!element) throw new Error(`${description} was not rendered.`);
  return element;
}

export function findElements(
  root: TestNode,
  predicate: (element: TestElement) => boolean,
): TestElement[] {
  const found: TestElement[] = [];
  const visit = (node: TestNode) => {
    if (node instanceof TestElement && predicate(node)) found.push(node);
    node.childNodes.forEach(visit);
  };
  visit(root);
  return found;
}

export function installSimulationPreparationTestDom({
  clipboard,
}: {
  clipboard?: { writeText: (value: string) => Promise<void> };
} = {}): {
  document: TestDocument;
  restore: () => void;
} {
  const previous = new Map<string, PropertyDescriptor | undefined>();
  const document = new TestDocument();
  class TestHtmlIFrameElement extends TestElement {}
  class TestWindowDocumentFragment extends TestDocumentFragment {
    constructor() {
      super(document);
    }
  }
  class TestResizeObserver {
    disconnect(): void {}
    observe(): void {}
    unobserve(): void {}
  }
  class TestMutationObserver {
    disconnect(): void {}
    observe(): void {}
    takeRecords(): never[] {
      return [];
    }
  }
  // Mirror the CSSStyleDeclaration read API used by layout hooks; unset custom
  // properties resolve to the empty string as in browsers.
  const getComputedStyle = () => ({
    direction: "ltr",
    getPropertyValue: (_name: string) => "",
  });
  const requestAnimationFrame = (callback: FrameRequestCallback) => {
    callback(0);
    return 1;
  };
  const cancelAnimationFrame = () => undefined;
  const navigator = { clipboard, userAgent: "FullmagTestDom/1.0" };
  const window = {
    document,
    DocumentFragment: TestWindowDocumentFragment,
    navigator,
    Element: TestElement,
    Event: TestEvent,
    HTMLElement: TestElement,
    HTMLFormElement: TestHTMLFormElement,
    HTMLSelectElement: TestHTMLSelectElement,
    HTMLIFrameElement: TestHtmlIFrameElement,
    location: { href: "http://localhost:3241/workspace", search: "" },
    innerWidth: 1280,
    innerHeight: 900,
    MutationObserver: TestMutationObserver,
    Node: TestNode,
    ResizeObserver: TestResizeObserver,
    cancelAnimationFrame,
    clearTimeout,
    getComputedStyle,
    requestAnimationFrame,
    setTimeout,
    addEventListener() {},
    removeEventListener() {},
  };
  document.defaultView = window;
  for (const [key, value] of Object.entries({
    document,
    DocumentFragment: TestWindowDocumentFragment,
    navigator,
    Element: TestElement,
    Event: TestEvent,
    HTMLElement: TestElement,
    HTMLFormElement: TestHTMLFormElement,
    HTMLSelectElement: TestHTMLSelectElement,
    MutationObserver: TestMutationObserver,
    Node: TestNode,
    ResizeObserver: TestResizeObserver,
    cancelAnimationFrame,
    getComputedStyle,
    requestAnimationFrame,
    window,
    IS_REACT_ACT_ENVIRONMENT: true,
  })) {
    previous.set(key, Object.getOwnPropertyDescriptor(globalThis, key));
    Object.defineProperty(globalThis, key, {
      configurable: true,
      value,
      writable: true,
    });
  }
  return {
    document,
    restore: () => {
      for (const [key, descriptor] of previous) {
        if (descriptor) Object.defineProperty(globalThis, key, descriptor);
        else Reflect.deleteProperty(globalThis, key);
      }
    },
  };
}
