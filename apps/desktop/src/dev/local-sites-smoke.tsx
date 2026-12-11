import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { LocalSitesPage } from "@/LocalSitesPage";
import { localSitesBridge } from "@/lib/bridge";
import "@/styles/app.css";

const root = document.getElementById("root");
if (!root) throw new Error("SMOKE_ROOT_MISSING");
createRoot(root).render(
  <StrictMode>
    <main className="p-6">
      <LocalSitesPage source={localSitesBridge} />
    </main>
  </StrictMode>,
);
