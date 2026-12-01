import { expect, test } from "bun:test";
import samples from "../../contract/dht-query.json";
import { normalizeDhtHash } from "./dht-query";

for (const [index, { input, hash }] of samples.valid.entries()) {
  test(`共享 Rust 样本有效哈希 ${index + 1}`, () => {
    expect(normalizeDhtHash(input)).toBe(hash);
  });
}

for (const [index, { input }] of samples.invalid.entries()) {
  test(`共享 Rust 样本拒绝无效哈希 ${index + 1}`, () => {
    expect(normalizeDhtHash(input)).toBeNull();
  });
}

test("4096 字节边界按 UTF-8 计算，外层空白先按 Rust 规则移除", () => {
  const hash = "0123456789abcdef0123456789abcdef01234567";
  const prefix = `magnet:?xt=urn:btih:${hash}&dn=`;
  const ascii = prefix + "a".repeat(4096 - prefix.length);
  expect(normalizeDhtHash(ascii)).toBe(hash);
  expect(normalizeDhtHash(`${ascii}a`)).toBeNull();
  const count = Math.floor((4096 - prefix.length) / 3);
  const multibyte = prefix + "名".repeat(count);
  expect(normalizeDhtHash(multibyte)).toBe(hash);
  expect(normalizeDhtHash(`${multibyte}名`)).toBeNull();
  expect(normalizeDhtHash(`${"\u0085".repeat(5000)}${hash}\r\n`)).toBe(hash);
});

test("预查结果只有标识，不携带磁力中的合成私密 Tracker 参数", () => {
  const hash = "0123456789abcdef0123456789abcdef01234567";
  const result = normalizeDhtHash(
    `magnet:?xt=urn:btih:${hash}&tr=https%3A%2F%2Ftracker.example.test%2Fsynthetic-passkey%2Fannounce&dn=synthetic-private-title`,
  );
  expect(result).toBe(hash);
  expect(result).not.toContain("synthetic-passkey");
  expect(result).not.toContain("synthetic-private-title");
});
