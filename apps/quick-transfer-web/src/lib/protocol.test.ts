import { expect, test } from "bun:test";
import samples from "../../../../crates/assemble-protocol/fixtures/quick-transfer.json";
import { base64, Cipher, invitationProof, parseInvitation } from "./crypto";
import {
  CHUNK_BYTES,
  controlPacket,
  dataPacket,
  isControl,
  isPoll,
  isSession,
  safeName,
} from "./protocol";

test("Rust 样本钉住匿名会话、密文信箱与分块协议", () => {
  expect(isSession(samples.sender)).toBe(true);
  expect(isSession(samples.receiver)).toBe(true);
  expect(isPoll(samples.poll)).toBe(true);
  expect(CHUNK_BYTES).toBe(samples.chunkBytes);
  expect(isSession({ ...samples.sender, role: "admin" })).toBe(false);
  expect(
    isPoll({
      ...samples.poll,
      frames: [{ sequence: 0, kind: "data", payload: "x" }],
    }),
  ).toBe(false);
  expect(
    isControl({ type: "offer", id: "0".repeat(32), name: "a.txt", size: -1 }),
  ).toBe(false);
  expect(controlPacket({ type: "cancel", id: "0".repeat(32) })[0]).toBe(0);
  const bytes = dataPacket("0".repeat(32), 123, new Uint8Array([1, 2]));
  expect(new DataView(bytes.buffer).getBigUint64(17)).toBe(123n);
  expect(bytes.slice(25)).toEqual(new Uint8Array([1, 2]));
  expect(safeName("../a\u0000:b.txt")).toBe(".._a__b.txt");
});

test("密钥只从链接片段读取，派生的邀请证明不能充当文件密钥", () => {
  const key = new Uint8Array(32).fill(7);
  const hash = `#${samples.sender.roomId}.${base64(key)}`;
  expect(parseInvitation(hash)?.secret).toEqual(key);
  expect(parseInvitation(hash.replace("#", "?"))).toBeNull();
  expect(invitationProof(key)).toHaveLength(64);
  expect(invitationProof(key)).not.toContain(base64(key));
});

test("双向密文可核验，篡改、换信道和换会话被拒绝；重放不会重复写入", async () => {
  const key = new Uint8Array(32).fill(8);
  const sender = new Cipher(samples.sender.roomId, "sender");
  const receiver = new Cipher(samples.sender.roomId, "receiver");
  const wrong = new Cipher("BBBBBBBBBBBBBBBBBBBBBB", "receiver");
  await Promise.all([
    sender.initialize(key),
    receiver.initialize(key),
    wrong.initialize(key),
  ]);
  const original = new TextEncoder().encode("仅在浏览器中存在的原文");
  const encrypted = await sender.encrypt(original, "data");
  expect(new TextDecoder().decode(encrypted)).not.toContain("原文");
  await expect(receiver.decrypt(encrypted, "signal")).rejects.toThrow(
    "QUICK_INTEGRITY",
  );
  await expect(wrong.decrypt(encrypted, "data")).rejects.toThrow(
    "QUICK_INTEGRITY",
  );
  const damaged = encrypted.slice();
  damaged[damaged.length - 1] ^= 1;
  await expect(receiver.decrypt(damaged, "data")).rejects.toThrow(
    "QUICK_INTEGRITY",
  );
  expect(await receiver.decrypt(encrypted, "data")).toEqual(original);
  expect(await receiver.decrypt(encrypted, "data")).toBeNull();
  const reply = await receiver.encrypt(original, "data");
  expect(await sender.decrypt(reply, "data")).toEqual(original);
  const reloaded = new Cipher(samples.sender.roomId, "sender");
  await reloaded.initialize(key);
  const other = await reloaded.encrypt(original, "data");
  expect(other.slice(1, 17)).not.toEqual(encrypted.slice(1, 17));
  expect(await receiver.decrypt(other, "data")).toEqual(original);
  sender.destroy();
  receiver.destroy();
  wrong.destroy();
  reloaded.destroy();
});
