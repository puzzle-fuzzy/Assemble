// 在用户选择文字的 frame 内执行。Chrome 序列化函数，因此不引用外围状态。
export function showMemoNotice(message: string, success: boolean) {
  const host = document.createElement("assemble-memo-notice");
  const shadow = host.attachShadow({ mode: "closed" });
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(`
    :host { all: initial; position: fixed; inset: auto 12px 12px auto;
      z-index: 2147483647; max-inline-size: calc(100vw - 24px); pointer-events: none;
      color: #fff; font: 14px/1.45 system-ui, sans-serif; }
    p { display: block; background: #222; border: 1px solid #666; border-radius: 8px;
      margin: 0; padding: 9px 12px; box-shadow: 0 4px 18px #0004; }
  `);
  shadow.adoptedStyleSheets = [sheet];
  const notice = document.createElement("p");
  notice.setAttribute("role", success ? "status" : "alert");
  shadow.append(notice);
  document.documentElement.append(host);
  requestAnimationFrame(() => {
    notice.textContent = message;
  });
  setTimeout(() => host.remove(), 5000);
}
