// 用户 2026-12-11 选定的应用图标：5×5 去四角，共 21 个全亮圆点。
//
// SVG 是可缩放原稿；桌面尺寸交给现有 Tauri CLI，托盘与手机复用同一几何。
// 正式版白色、开发版红色；桌面透明，手机沿用不透明底图。
//
//   bun run icons          更新桌面、托盘与手机图标，不替换已安装的应用。
//
// 仅依赖 Bun 与 Node 内置模块，不需要图像库。

import { copyFileSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { deflateSync } from "node:zlib";
import {
  appIconSvg,
  ICON_FIRST_CENTER,
  ICON_GRID,
  ICON_PITCH,
  ICON_RADIUS,
  ICON_VARIANTS,
  ICON_VIEW_SIZE,
  type IconVariant,
} from "../../packages/display/src/brand.ts";

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "../..");
const iconDir = join(here, "../../apps/desktop/src-tauri/icons");
const phoneIcons = join(root, "apps/ios/App/Assets.xcassets");

const SOURCE_SIZE = 1024;
const TRAY_SIZE = 44;

// 圆点按参考图保持直径/间距比例，不能因缩放变成方形像素。
const BACKGROUND = [11, 11, 11] as const;
const DESKTOP_ICONS = [
  "32x32.png",
  "64x64.png",
  "128x128.png",
  "128x128@2x.png",
  "icon.png",
  "icon.ico",
  "icon.icns",
  "StoreLogo.png",
  "Square30x30Logo.png",
  "Square44x44Logo.png",
  "Square71x71Logo.png",
  "Square89x89Logo.png",
  "Square107x107Logo.png",
  "Square142x142Logo.png",
  "Square150x150Logo.png",
  "Square284x284Logo.png",
  "Square310x310Logo.png",
];

type Rgba = readonly [number, number, number, number];
type Pixel = (x: number, y: number) => Rgba;

function crc32(bytes: Uint8Array): number {
  let crc = -1;
  for (const byte of bytes) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit += 1) {
      crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
    }
  }
  return (crc ^ -1) >>> 0;
}

function chunk(type: string, data: Uint8Array): Buffer {
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length);
  const body = Buffer.concat([Buffer.from(type, "ascii"), Buffer.from(data)]);
  const checksum = Buffer.alloc(4);
  checksum.writeUInt32BE(crc32(body));
  return Buffer.concat([length, body, checksum]);
}

// `opaque` 为真时只写三个通道：手机上的图标不许带透明通道。
function encodePng(size: number, pixel: Pixel, opaque = false): Buffer {
  const channels = opaque ? 3 : 4;
  const stride = size * channels + 1;
  const raw = Buffer.alloc(stride * size);
  for (let y = 0; y < size; y += 1) {
    raw[y * stride] = 0;
    for (let x = 0; x < size; x += 1) {
      const [red, green, blue, alpha] = pixel(x, y);
      const offset = y * stride + 1 + x * channels;
      raw[offset] = red;
      raw[offset + 1] = green;
      raw[offset + 2] = blue;
      if (!opaque) raw[offset + 3] = alpha;
    }
  }
  const header = Buffer.alloc(13);
  header.writeUInt32BE(size, 0);
  header.writeUInt32BE(size, 4);
  header[8] = 8;
  header[9] = opaque ? 2 : 6;
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", header),
    chunk("IDAT", deflateSync(raw)),
    chunk("IEND", new Uint8Array()),
  ]);
}

// 以 4×4 超采样估算一个像素里图形覆盖的比例，得到 0 到 1 之间的覆盖率。
function coverage(
  x: number,
  y: number,
  inside: (px: number, py: number) => boolean,
): number {
  const samples = 4;
  let hits = 0;
  for (let sy = 0; sy < samples; sy += 1) {
    for (let sx = 0; sx < samples; sx += 1) {
      if (inside(x + (sx + 0.5) / samples, y + (sy + 0.5) / samples)) hits += 1;
    }
  }
  return hits / (samples * samples);
}

function inDots(px: number, py: number, size: number): boolean {
  const x = (px / size) * ICON_VIEW_SIZE;
  const y = (py / size) * ICON_VIEW_SIZE;
  const column = Math.round((x - ICON_FIRST_CENTER) / ICON_PITCH);
  const row = Math.round((y - ICON_FIRST_CENTER) / ICON_PITCH);
  if (
    row < 0 ||
    row >= ICON_GRID.length ||
    column < 0 ||
    column >= ICON_GRID[row]?.length
  ) {
    return false;
  }
  if (ICON_GRID[row]?.[column] !== "#") return false;
  const dx = x - (ICON_FIRST_CENTER + column * ICON_PITCH);
  const dy = y - (ICON_FIRST_CENTER + row * ICON_PITCH);
  return dx * dx + dy * dy <= ICON_RADIUS * ICON_RADIUS;
}

// 手机沿用不透明画布；圆点的几何与桌面一致，圆角交给系统。
function phoneIconImage(variant: IconVariant): Buffer {
  const size = SOURCE_SIZE;
  return encodePng(
    size,
    (x, y) => {
      const mark = coverage(x, y, (px, py) => inDots(px, py, size));
      const blend = ICON_VARIANTS[variant].rgb.map(
        (channel, index) => channel * mark + BACKGROUND[index] * (1 - mark),
      );
      return [
        Math.round(blend[0] ?? 0),
        Math.round(blend[1] ?? 0),
        Math.round(blend[2] ?? 0),
        255,
      ];
    },
    true,
  );
}

// Windows 保留环境颜色；macOS 正式模板图按 Alpha 由系统适配深浅外观。
function trayIcon(variant: IconVariant): Buffer {
  return encodePng(TRAY_SIZE, (x, y) => [
    ...ICON_VARIANTS[variant].rgb,
    Math.round(255 * coverage(x, y, (px, py) => inDots(px, py, TRAY_SIZE))),
  ]);
}

function main(): void {
  for (const variant of ["production", "development"] as const)
    generateVariant(variant);
  // 保留旧影视站 favicon 地址，避免缓存的 HTML 继续显示旧图标。
  writeFileSync(
    join(root, "apps/media-web/public/favicon.svg"),
    appIconSvg("production"),
  );
  console.log("已更新正式白色、开发红色的桌面、托盘、网页与手机图标");
}

function generateVariant(variant: IconVariant): void {
  const destination =
    variant === "production" ? iconDir : join(iconDir, "development");
  mkdirSync(destination, { recursive: true });
  const source = join(destination, "icon.svg");
  const generated = join(root, ".artifacts", "app-icons", variant);
  mkdirSync(generated, { recursive: true });
  writeFileSync(source, appIconSvg(variant));
  const result = Bun.spawnSync(
    [
      process.execPath,
      "run",
      "--filter",
      "@assemble/desktop",
      "tauri",
      "icon",
      source,
      "--output",
      generated,
    ],
    { cwd: root, stdout: "inherit", stderr: "inherit" },
  );
  if (result.exitCode !== 0) throw new Error("ICON_GENERATION_FAILED");
  for (const file of DESKTOP_ICONS)
    copyFileSync(join(generated, file), join(destination, file));
  writeFileSync(join(destination, "tray-icon.png"), trayIcon(variant));
  const phoneSet = join(
    phoneIcons,
    variant === "production" ? "AppIcon.appiconset" : "AppIconDev.appiconset",
  );
  mkdirSync(phoneSet, { recursive: true });
  writeFileSync(join(phoneSet, "icon.png"), phoneIconImage(variant));
  writeFileSync(
    join(phoneSet, "Contents.json"),
    `${JSON.stringify({ images: [{ filename: "icon.png", idiom: "universal", platform: "ios", size: "1024x1024" }], info: { author: "xcode", version: 1 } }, null, 2)}\n`,
  );
}

if (import.meta.main) {
  main();
}
