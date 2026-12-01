// 预查只携带规范哈希，磁力中的 Tracker 参数不进入 URL；服务端仍作最终校验。
// Rust 的 str::trim 使用 Unicode White_Space，与 JavaScript trim 对 NEL、BOM 的处理不同。
const whitespace = /^\p{White_Space}+|\p{White_Space}+$/gu;
const encoder = new TextEncoder();
const base32 = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

export function normalizeDhtHash(value: string): string | null {
  const input = value.replace(whitespace, "");
  if (encoder.encode(input).length > 4096) return null;

  if (input.startsWith("magnet:")) {
    let uri: URL;
    try {
      uri = new URL(input);
    } catch {
      return null;
    }
    let expected: string | null = null;
    for (const [key, value] of uri.searchParams) {
      if (key !== "xt" || !value.startsWith("urn:btih:")) continue;
      const hash = normalizeDhtHash(value.slice("urn:btih:".length));
      if (hash === null || (expected !== null && hash !== expected))
        return null;
      expected = hash;
    }
    return expected;
  }

  if (input.length === 40 && !/[^0-9A-Fa-f]/.test(input))
    return input.toLowerCase();
  if (input.length !== 32 || /[^A-Za-z2-7]/.test(input)) return null;

  // 160 位标识不能经过 Number，保留全部位数后再转成固定 40 位十六进制。
  let bits = 0n;
  for (const character of input.toUpperCase())
    bits = (bits << 5n) | BigInt(base32.indexOf(character));
  return bits.toString(16).padStart(40, "0");
}
