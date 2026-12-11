// 用户选定的 21 个全亮圆点；各端共享几何，颜色只由构建环境决定。
export const ICON_GRID = [".###.", "#####", "#####", "#####", ".###."];
export const ICON_VIEW_SIZE = 128;
export const ICON_FIRST_CENTER = 24;
export const ICON_PITCH = 20;
export const ICON_RADIUS = 7;
export const ICON_VARIANTS = {
  production: {
    hex: "#FFFFFF",
    rgb: [255, 255, 255] as const,
    filename: "app-icon-white.svg",
  },
  development: {
    hex: "#EF4444",
    rgb: [239, 68, 68] as const,
    filename: "app-icon-red.svg",
  },
} as const;
export type IconVariant = keyof typeof ICON_VARIANTS;

export function appIconSvg(variant: IconVariant): string {
  const dots = ICON_GRID.flatMap((line, row) =>
    [...line].flatMap((dot, column) =>
      dot === "#"
        ? [
            `    <circle cx="${ICON_FIRST_CENTER + column * ICON_PITCH}" cy="${ICON_FIRST_CENTER + row * ICON_PITCH}" r="${ICON_RADIUS}"/>`,
          ]
        : [],
    ),
  );
  return `<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024" viewBox="0 0 ${ICON_VIEW_SIZE} ${ICON_VIEW_SIZE}">\n  <title>Assemble</title>\n  <g fill="${ICON_VARIANTS[variant].hex}">\n${dots.join("\n")}\n  </g>\n</svg>\n`;
}
