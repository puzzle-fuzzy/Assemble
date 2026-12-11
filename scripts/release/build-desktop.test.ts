import { describe, expect, test } from "bun:test";
import {
  buildArguments,
  buildVersion,
  commitCount,
  localSigningIdentity,
  versionFor,
} from "./build-desktop.ts";

const VERSION = '{"version":"0.1.431"}';
// `security find-identity -p codesigning` 的输出里和本地证书有关的那一行。
const LOCAL =
  '  2) 9756FFD1B4E7B2F4EE4A2B7CF3A0E1A52C4D6B8E "Assemble Local Signing" (CSSMERR_TP_NOT_TRUSTED)';
const LISTING = `  1) 111122223333444455556666777788889999AAAA "Another Identity"\n${LOCAL}\n     2 valid identities found\n`;

describe("打包时签名", () => {
  test("钥匙串里恰好有一个本地证书时，把它连同版本一起交给 tauri build", () => {
    expect(localSigningIdentity(LISTING)).toBe("Assemble Local Signing");
    expect(buildArguments("0.1.431", [], "Assemble Local Signing")).toEqual([
      "x",
      "tauri",
      "build",
      "--config",
      JSON.stringify({
        version: "0.1.431",
        bundle: {
          macOS: {
            signingIdentity: "Assemble Local Signing",
            hardenedRuntime: false,
          },
        },
      }),
    ]);
  });

  test("没有本地证书、或者有两个同名身份时，不交给打包工具", () => {
    // 持续集成和别的电脑上没有这张证书：配置和以前一模一样。
    expect(
      localSigningIdentity('  1) 1111222233334444 "Another Identity"\n'),
    ).toBeUndefined();
    expect(localSigningIdentity("")).toBeUndefined();
    // 两个同名身份 codesign 无从选择：这里当作没有，随后的签名脚本会报出来。
    expect(localSigningIdentity(`${LISTING}${LOCAL}\n`)).toBeUndefined();
    expect(buildArguments("0.1.431", [])).toEqual([
      "x",
      "tauri",
      "build",
      "--config",
      VERSION,
    ]);
  });

  test("调用方转交的参数排在签名配置之后", () => {
    expect(
      buildArguments(
        "0.1.431",
        ["--ci", "--config", '{"identifier":"test.assemble.updater"}'],
        "Assemble Local Signing",
      ).slice(-3),
    ).toEqual(["--ci", "--config", '{"identifier":"test.assemble.updater"}']);
  });
});

describe("打包桌面应用", () => {
  test("版本是 0.1 加提交数", () => {
    expect(versionFor(1)).toBe("0.1.1");
    expect(versionFor(431)).toBe("0.1.431");
    expect(
      commitCount((args) => {
        expect(args).toEqual(["rev-list", "--count", "HEAD"]);
        return "431\n";
      }),
    ).toBe(431);
  });

  test("提交数不是正整数就失败：浅克隆算出来的提交数不能用", () => {
    for (const output of ["", "0", "-3", "1.5", "many"]) {
      expect(() => commitCount(() => output)).toThrow("commit count");
    }
  });

  test("版本缺省是算出来的那一个，明确指定时才用指定的", () => {
    expect(buildVersion({}, 431)).toBe("0.1.431");
    expect(buildVersion({ ASSEMBLE_BUILD_VERSION: "" }, 431)).toBe("0.1.431");
    expect(buildVersion({ ASSEMBLE_BUILD_VERSION: " 0.1.1000 " }, 431)).toBe(
      "0.1.1000",
    );
    // 指定的版本会装进应用并被自动更新拿来比先后：只认三段数字。
    for (const version of ["0.1", "latest", "0.1.431-beta", "v0.1.431"]) {
      expect(() =>
        buildVersion({ ASSEMBLE_BUILD_VERSION: version }, 431),
      ).toThrow("ASSEMBLE_BUILD_VERSION");
    }
  });

  test("版本经 --config 并进配置，其余参数原样交给 tauri build", () => {
    expect(buildArguments("0.1.431", [])).toEqual([
      "x",
      "tauri",
      "build",
      "--config",
      '{"version":"0.1.431"}',
    ]);
    // 另一份 --config 排在后面：Tauri 按顺序合并，后一份盖住前一份的同名项。
    expect(
      buildArguments("0.1.1000", [
        "--debug",
        "--config",
        '{"identifier":"test.assemble.updater"}',
      ]),
    ).toEqual([
      "x",
      "tauri",
      "build",
      "--config",
      "src-tauri/tauri.dev.conf.json",
      "--config",
      '{"version":"0.1.1000"}',
      "--debug",
      "--config",
      '{"identifier":"test.assemble.updater"}',
    ]);
  });
});
