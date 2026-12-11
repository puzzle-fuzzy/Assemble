import {
  appIconsPlugin,
  displayPreferencesPlugin,
} from "@assemble/display/vite";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

export default defineConfig({
  base: "/quick/",
  plugins: [
    appIconsPlugin(),
    displayPreferencesPlugin(),
    react(),
    tailwindcss(),
  ],
  clearScreen: false,
  server: {
    host: "127.0.0.1",
    port: 1424,
    strictPort: true,
    // 本地联调也核验浏览器的真实来源，由后端显式配置 1424；不伪造 Origin。
    proxy: { "/v1/quick": "http://127.0.0.1:8787" },
  },
});
