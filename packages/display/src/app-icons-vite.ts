import type { Plugin } from "vite";
import { appIconSvg, ICON_VARIANTS, type IconVariant } from "./brand.ts";

// 独立文件名避免浏览器把正式白色和开发红色的 favicon 缓存混用。
export function appIconsPlugin(): Plugin {
  let base = "/";
  let variant: IconVariant = "production";
  return {
    name: "assemble-app-icons",
    configResolved(config) {
      base = config.base;
      variant = config.command === "serve" ? "development" : "production";
    },
    transformIndexHtml: {
      order: "post",
      handler: () => [
        {
          tag: "link",
          attrs: {
            rel: "icon",
            type: "image/svg+xml",
            href: `${base}${ICON_VARIANTS[variant].filename}`,
          },
          injectTo: "head",
        },
      ],
    },
    configureServer(server) {
      server.middlewares.use((request, response, next) => {
        if (
          request.url?.split("?")[0] !==
          `${base}${ICON_VARIANTS[variant].filename}`
        ) {
          next();
          return;
        }
        response.setHeader("Content-Type", "image/svg+xml; charset=utf-8");
        response.setHeader("Cache-Control", "no-store");
        response.end(appIconSvg(variant));
      });
    },
    generateBundle() {
      this.emitFile({
        type: "asset",
        fileName: ICON_VARIANTS[variant].filename,
        source: appIconSvg(variant),
      });
    },
  };
}
