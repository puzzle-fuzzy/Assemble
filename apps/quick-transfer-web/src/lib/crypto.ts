import { sha256 } from "@noble/hashes/sha2.js";
import { encoder, type FrameKind, hex, type Role } from "./protocol";

export function base64(bytes: Uint8Array): string {
  let binary = "";
  for (let offset = 0; offset < bytes.length; offset += 8192)
    binary += String.fromCharCode(...bytes.subarray(offset, offset + 8192));
  return btoa(binary)
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/g, "");
}
export function unbase64(value: string): Uint8Array<ArrayBuffer> {
  if (!/^[\w-]+$/.test(value) || value.length > 65536)
    throw new Error("QUICK_INVALID");
  const text = atob(value.replace(/-/g, "+").replace(/_/g, "/"));
  return Uint8Array.from(text, (letter) => letter.charCodeAt(0));
}
export function invitationProof(secret: Uint8Array): string {
  return hex(
    sha256(
      new Uint8Array([
        ...encoder.encode("assemble.quick.invite.v1:"),
        ...secret,
      ]),
    ),
  );
}
export function parseInvitation(
  hash: string,
): { room: string; secret: Uint8Array<ArrayBuffer> } | null {
  const match = /^#([\w-]{22})\.([\w-]{43})$/.exec(hash);
  if (!match) return null;
  const secret = unbase64(match[2]);
  return secret.length === 32 ? { room: match[1], secret } : null;
}

interface ReadKey {
  key: CryptoKey;
  highest: number;
  seen: Set<number>;
}

/** 每次页面实例使用独立 HKDF 盐；计数器不回绕，避免重载和双向通信复用 GCM nonce。 */
export class Cipher {
  private root: CryptoKey | null = null;
  private writeKey: CryptoKey | null = null;
  private readonly salt = crypto.getRandomValues(new Uint8Array(16));
  private counter = 0;
  private reads = new Map<string, ReadKey>();
  private readonly role: Role;
  private readonly room: string;

  constructor(room: string, role: Role) {
    this.room = room;
    this.role = role;
  }
  async initialize(secret: Uint8Array<ArrayBuffer>) {
    this.root = await crypto.subtle.importKey("raw", secret, "HKDF", false, [
      "deriveKey",
    ]);
    this.writeKey = await this.derive(this.salt, this.role);
  }
  private async derive(
    salt: Uint8Array<ArrayBuffer>,
    role: Role,
  ): Promise<CryptoKey> {
    if (!this.root) throw new Error("QUICK_CLOSED");
    return crypto.subtle.deriveKey(
      {
        name: "HKDF",
        hash: "SHA-256",
        salt,
        info: encoder.encode(`assemble.quick.data.v1:${this.room}:${role}`),
      },
      this.root,
      { name: "AES-GCM", length: 256 },
      false,
      ["encrypt", "decrypt"],
    );
  }
  async encrypt(
    bytes: Uint8Array<ArrayBuffer>,
    kind: FrameKind,
  ): Promise<Uint8Array<ArrayBuffer>> {
    if (!this.writeKey || this.counter >= 0xffffffff)
      throw new Error("QUICK_CLOSED");
    const counter = ++this.counter;
    const iv = new Uint8Array(12);
    new DataView(iv.buffer).setUint32(8, counter);
    const encrypted = await crypto.subtle.encrypt(
      {
        name: "AES-GCM",
        iv,
        additionalData: encoder.encode(`${this.room}:${kind}`),
      },
      this.writeKey,
      bytes,
    );
    const result = new Uint8Array(21 + encrypted.byteLength);
    result[0] = 1;
    result.set(this.salt, 1);
    new DataView(result.buffer).setUint32(17, counter);
    result.set(new Uint8Array(encrypted), 21);
    return result;
  }
  async decrypt(
    bytes: Uint8Array<ArrayBuffer>,
    kind: FrameKind,
  ): Promise<Uint8Array<ArrayBuffer> | null> {
    if (bytes.length < 37 || bytes[0] !== 1) throw new Error("QUICK_INTEGRITY");
    const salt = bytes.slice(1, 17);
    const signature = base64(salt);
    const counter = new DataView(
      bytes.buffer,
      bytes.byteOffset,
      bytes.byteLength,
    ).getUint32(17);
    if (counter === 0) throw new Error("QUICK_INTEGRITY");
    let read = this.reads.get(signature);
    if (!read) {
      if (this.reads.size >= 8) throw new Error("QUICK_INTEGRITY");
      read = {
        key: await this.derive(
          salt,
          this.role === "sender" ? "receiver" : "sender",
        ),
        highest: 0,
        seen: new Set(),
      };
      this.reads.set(signature, read);
    }
    if (read.seen.has(counter) || counter < read.highest - 512) return null;
    const iv = new Uint8Array(12);
    new DataView(iv.buffer).setUint32(8, counter);
    let result: ArrayBuffer;
    try {
      result = await crypto.subtle.decrypt(
        {
          name: "AES-GCM",
          iv,
          additionalData: encoder.encode(`${this.room}:${kind}`),
        },
        read.key,
        bytes.subarray(21),
      );
    } catch {
      throw new Error("QUICK_INTEGRITY");
    }
    read.highest = Math.max(read.highest, counter);
    read.seen.add(counter);
    for (const value of read.seen)
      if (value < read.highest - 512) read.seen.delete(value);
    return new Uint8Array(result);
  }
  destroy() {
    this.root = null;
    this.writeKey = null;
    this.reads.clear();
    this.salt.fill(0);
  }
}
