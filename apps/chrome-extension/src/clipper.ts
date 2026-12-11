import type { LucideIconData } from "lucide-react";
import { type MemoSelection, memoFeedback, selectionError } from "./memo";
import type { PopupReply } from "./protocol";

declare const ASSEMBLE_MEMO_ICON: LucideIconData;

function memoIcon() {
  const namespace = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(namespace, "svg");
  for (const [name, value] of Object.entries({
    viewBox: "0 0 24 24",
    width: "18",
    height: "18",
    fill: "none",
    stroke: "currentColor",
    "stroke-width": "1.75",
    "stroke-linecap": "round",
    "stroke-linejoin": "round",
    "aria-hidden": "true",
    focusable: "false",
  }))
    svg.setAttribute(name, value);
  for (const [tag, attributes] of ASSEMBLE_MEMO_ICON.node) {
    const node = document.createElementNS(namespace, tag);
    for (const [name, value] of Object.entries(attributes)) {
      if (
        name !== "key" &&
        (typeof value === "string" || typeof value === "number")
      )
        node.setAttribute(name, String(value));
    }
    svg.append(node);
  }
  return svg;
}

const editorSelector =
  'input, textarea, select, [contenteditable]:not([contenteditable="false"]), [role="textbox"]';

function isEditor(node: Node | null): boolean {
  const element = node instanceof Element ? node : node?.parentElement;
  return Boolean(element?.closest(editorSelector));
}

function selectedText() {
  const selection = document.getSelection();
  if (!selection || selection.isCollapsed || selection.rangeCount !== 1)
    return null;
  let focused = document.activeElement;
  while (focused?.shadowRoot?.activeElement)
    focused = focused.shadowRoot.activeElement;
  if (
    isEditor(focused) ||
    isEditor(selection.anchorNode) ||
    isEditor(selection.focusNode)
  )
    return null;
  const range = selection.getRangeAt(0);
  const ancestor = range.commonAncestorContainer;
  if (
    ancestor instanceof Element &&
    Array.from(ancestor.querySelectorAll(editorSelector)).some(
      (editor) =>
        editor.getClientRects().length && range.intersectsNode(editor),
    )
  )
    return null;
  return selection.toString().trim() ? { selection, range } : null;
}

function sameRange(a: Range, b: Range) {
  return (
    a.startContainer === b.startContainer &&
    a.startOffset === b.startOffset &&
    a.endContainer === b.endContainer &&
    a.endOffset === b.endOffset
  );
}

function newRequestId() {
  if (typeof crypto.randomUUID === "function") return crypto.randomUUID();
  // 普通 HTTP 页面没有 randomUUID，仍可用 getRandomValues 生成同样的随机标识。
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  bytes[6] = (bytes[6] & 15) | 64;
  bytes[8] = (bytes[8] & 63) | 128;
  const hex = Array.from(bytes, (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

type Bounds = Pick<DOMRectReadOnly, "left" | "right" | "top" | "bottom">;

function visibleAnchor(range: Range, viewport: Bounds): Bounds | null {
  const visible = { ...viewport };
  const ancestor = range.commonAncestorContainer;
  let element = ancestor instanceof Element ? ancestor : ancestor.parentElement;
  while (element && element !== document.documentElement) {
    const { overflowX, overflowY } = getComputedStyle(element);
    // Range 的矩形仍包含被滚动容器遮住的文字，要按每层容器实际裁剪。
    if (
      (overflowX !== "visible" || overflowY !== "visible") &&
      element.getClientRects().length
    ) {
      const bounds = element.getBoundingClientRect();
      if (overflowX !== "visible") {
        const left = bounds.left + element.clientLeft;
        visible.left = Math.max(visible.left, left);
        visible.right = Math.min(visible.right, left + element.clientWidth);
      }
      if (overflowY !== "visible") {
        const top = bounds.top + element.clientTop;
        visible.top = Math.max(visible.top, top);
        visible.bottom = Math.min(visible.bottom, top + element.clientHeight);
      }
    }
    element = element.parentElement;
  }
  const rects = range.getClientRects();
  for (let index = rects.length - 1; index >= 0; index--) {
    const rect = rects[index];
    const anchor = {
      left: Math.max(rect.left, visible.left),
      right: Math.min(rect.right, visible.right),
      top: Math.max(rect.top, visible.top),
      bottom: Math.min(rect.bottom, visible.bottom),
    };
    if (anchor.left < anchor.right && anchor.top < anchor.bottom) return anchor;
  }
  return null;
}

function place(host: HTMLElement, range: Range) {
  const viewport = window.visualViewport;
  const left = viewport?.offsetLeft ?? 0;
  const top = viewport?.offsetTop ?? 0;
  const right = left + (viewport?.width ?? window.innerWidth);
  const bottom = top + (viewport?.height ?? window.innerHeight);
  const anchor = visibleAnchor(range, { left, top, right, bottom });
  host.hidden = !anchor;
  if (!anchor) return;
  const gap = 8;
  host.style.maxWidth = `${Math.max(0, right - left - gap * 2)}px`;
  const { width, height } = host.getBoundingClientRect();
  host.style.left = `${Math.max(left + gap, Math.min(anchor.right - width, right - width - gap))}px`;
  const above = anchor.top - height - gap;
  const below = anchor.bottom + gap;
  host.style.top = `${Math.max(top + gap, Math.min(above >= top + gap ? above : below, bottom - height - gap))}px`;
}

interface ActiveSelection {
  range: Range;
  requestId: string;
  pending: boolean;
  result?: PopupReply;
}

function startClipper() {
  // 扩展重载会留下旧 DOM，但旧脚本上下文已失效；替换后不会出现两个浮层。
  document.querySelectorAll("assemble-memo-clipper").forEach((element) => {
    element.remove();
  });
  const host = document.createElement("assemble-memo-clipper");
  host.hidden = true;
  const shadow = host.attachShadow({ mode: "closed" });
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(`
    :host { all: initial; position: fixed; z-index: 2147483647;
      font: 14px/1.4 system-ui, sans-serif; color: #fff; }
    :host([hidden]), [hidden] { display: none !important; }
    div { display: flex; align-items: center; gap: 4px; padding: 3px;
      border-radius: 9px; border: 1px solid #3f3f46; background: #18181b;
      box-shadow: 0 2px 8px #0003; }
    span:not(:empty) { padding: 4px 8px; overflow-wrap: anywhere; }
    button { appearance: none; display: inline-flex; align-items: center;
      justify-content: center; border: 0; border-radius: 6px; padding: 7px;
      min-inline-size: 32px; min-block-size: 32px;
      background: transparent; color: inherit; font: inherit; cursor: pointer; }
    svg { display: block; flex: none; }
    @media (hover: hover) { button:hover { background: #303036; } }
    @media (pointer: coarse) { button { min-inline-size: 44px; min-block-size: 44px; } }
    button:active { background: #3f3f46; }
    button:focus-visible { outline: 2px solid #90b3ff; outline-offset: 1px; }
    button:disabled { opacity: .65; cursor: default; }
  `);
  shadow.adoptedStyleSheets = [sheet];
  const toolbar = document.createElement("div");
  const save = document.createElement("button");
  save.type = "button";
  save.append(memoIcon());
  const status = document.createElement("span");
  status.setAttribute("role", "status");
  const saveLabel = chrome.i18n.getMessage("memoSave");
  const busyLabel = chrome.i18n.getMessage("memoSaving");
  toolbar.append(save, status);
  shadow.append(toolbar);
  document.documentElement.append(host);

  let active: ActiveSelection | null = null;
  let suppressed: Range | null = null;
  let scheduled = false;
  function render(current: ActiveSelection) {
    save.setAttribute("aria-label", saveLabel);
    save.title = current.pending ? busyLabel : saveLabel;
    save.setAttribute("aria-busy", String(current.pending));
    save.disabled = current.pending;
    save.hidden = current.result?.ok === true;
    status.textContent = current.pending
      ? busyLabel
      : current.result
        ? memoFeedback(current.result)
        : "";
    place(host, current.range);
  }
  function update() {
    const current = selectedText();
    if (!current) {
      active = null;
      suppressed = null;
      host.hidden = true;
      return;
    }
    if (suppressed && sameRange(suppressed, current.range)) return;
    suppressed = null;
    if (!active || !sameRange(active.range, current.range)) {
      active = {
        range: current.range.cloneRange(),
        requestId: newRequestId(),
        pending: false,
      };
    }
    render(active);
  }
  function queueUpdate() {
    if (scheduled) return;
    scheduled = true;
    requestAnimationFrame(() => {
      scheduled = false;
      update();
    });
  }
  function hide() {
    if (!active || host.hidden || active.pending) return;
    suppressed = active.range;
    active = null;
    host.hidden = true;
  }

  save.addEventListener("click", async (event) => {
    if (
      !event.isTrusted ||
      !active ||
      active.pending ||
      host.hidden ||
      save.hidden
    )
      return;
    const current = active;
    const selected = selectedText();
    if (!selected || !sameRange(current.range, selected.range)) return;
    const body = selected.selection.toString();
    const error = selectionError(current.requestId, body);
    if (error) {
      current.result = { ok: false, code: error };
      render(current);
      return;
    }
    current.pending = true;
    current.result = undefined;
    render(current);
    const request: MemoSelection = {
      type: "saveMemoSelection",
      requestId: current.requestId,
      body,
    };
    try {
      current.result = (await chrome.runtime.sendMessage(request)) ?? {
        ok: false,
        code: "BROWSER_NOT_CONNECTED",
      };
    } catch {
      current.result = { ok: false, code: "BROWSER_NOT_CONNECTED" };
    }
    current.pending = false;
    if (active === current) render(current);
  });
  toolbar.addEventListener("pointerdown", (event) => {
    if (event.isTrusted && event.button === 0) event.preventDefault();
  });
  document.addEventListener("keydown", (event) => {
    if (event.isTrusted && event.key === "Escape") hide();
  });
  document.addEventListener("selectionchange", queueUpdate);
  window.addEventListener("scroll", queueUpdate, {
    capture: true,
    passive: true,
  });
  window.addEventListener("resize", queueUpdate);
  window.visualViewport?.addEventListener("scroll", queueUpdate);
  window.visualViewport?.addEventListener("resize", queueUpdate);
  queueUpdate();
}

const page = globalThis as { __assembleMemoClipper?: boolean };
if (document.contentType === "text/html" && !page.__assembleMemoClipper) {
  startClipper();
  page.__assembleMemoClipper = true;
}
