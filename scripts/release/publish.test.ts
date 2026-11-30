import { describe, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  mkdirSync,
  mkdtempSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { assertLocallySigned } from "./publish.ts";

describe("发布桌面端的更新", () => {
  test.skipIf(process.platform !== "darwin")(
    "没用本地证书签的应用包发不出去，签了也不完整的不行",
    () => {
      const dir = mkdtempSync(join(tmpdir(), "assemble-publish-"));
      try {
        const bundle = join(dir, "Probe.app");
        mkdirSync(join(bundle, "Contents/MacOS"), { recursive: true });
        copyFileSync("/usr/bin/true", join(bundle, "Contents/MacOS/probe"));
        chmodSync(join(bundle, "Contents/MacOS/probe"), 0o755);
        writeFileSync(
          join(bundle, "Contents/Info.plist"),
          `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>test.assemble.publish-probe</string>
  <key>CFBundleExecutable</key><string>probe</string>
</dict></plist>`,
        );
        const unsigned = (): unknown => assertLocallySigned(bundle);
        expect(unsigned).toThrow('不是用"Assemble Local Signing"签的');
        // 临时签名同样不行：换了签名，系统就不认得更新后的应用。
        expect(
          spawnSync("/usr/bin/codesign", ["--force", "--sign", "-", bundle])
            .status,
        ).toBe(0);
        expect(unsigned).toThrow('不是用"Assemble Local Signing"签的');
      } finally {
        rmSync(dir, { recursive: true, force: true });
      }
    },
  );
});
