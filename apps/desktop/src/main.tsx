import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "@/App";
import { SendPanel } from "@/SendPanel";
import "@/styles/app.css";

// 由原生窗口的地址选择发送面板或主窗口，并让主窗口匹配原生顶栏样式。
const which = new URLSearchParams(window.location.search).get("window");

const root = document.getElementById("root");
if (!root) throw new Error("缺少 #root 容器");

createRoot(root).render(
  <StrictMode>
    {which === "send" ? (
      <SendPanel />
    ) : (
      <App
        overlayTitlebar={which === "main-overlay"}
        windowsTitlebar={which === "main-windows"}
      />
    )}
  </StrictMode>,
);

import "@assemble/display";
