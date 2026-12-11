export type Role = "sender" | "receiver";
export type FrameKind = "signal" | "data";
export interface Session {
  roomId: string;
  role: Role;
  paired: boolean;
  expiresInSeconds: number;
}
export interface Frame {
  sequence: number;
  kind: FrameKind;
  payload: string;
}
export interface Poll {
  paired: boolean;
  peerPresent: boolean;
  expiresInSeconds: number;
  frames: Frame[];
}
export const CHUNK_BYTES = 16 * 1024;
export const MEMORY_LIMIT = 128 * 1024 * 1024;

function record(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === "object" && !Array.isArray(value);
}
export function isSession(value: unknown): value is Session {
  return (
    record(value) &&
    typeof value.roomId === "string" &&
    /^[\w-]{22}$/.test(value.roomId) &&
    (value.role === "sender" || value.role === "receiver") &&
    typeof value.paired === "boolean" &&
    Number.isSafeInteger(value.expiresInSeconds) &&
    Number(value.expiresInSeconds) >= 0
  );
}
export function isPoll(value: unknown): value is Poll {
  return (
    record(value) &&
    typeof value.paired === "boolean" &&
    typeof value.peerPresent === "boolean" &&
    Number.isSafeInteger(value.expiresInSeconds) &&
    Number(value.expiresInSeconds) >= 0 &&
    Array.isArray(value.frames) &&
    value.frames.length <= 16 &&
    value.frames.every(
      (frame) =>
        record(frame) &&
        Number.isSafeInteger(frame.sequence) &&
        Number(frame.sequence) > 0 &&
        (frame.kind === "signal" || frame.kind === "data") &&
        typeof frame.payload === "string" &&
        frame.payload.length > 0 &&
        frame.payload.length <= 65536,
    )
  );
}

export interface Offer {
  type: "offer";
  id: string;
  name: string;
  size: number;
}
export type Control =
  | Offer
  | { type: "accept" | "decline" | "cancel" | "retry"; id: string }
  | { type: "start"; id: string; offerId: string }
  | { type: "end"; id: string; digest: string }
  | { type: "ack"; id: string; bytes: number; complete: boolean };

export function isControl(value: unknown): value is Control {
  if (
    !record(value) ||
    typeof value.id !== "string" ||
    !/^[a-f0-9]{32}$/.test(value.id)
  )
    return false;
  switch (value.type) {
    case "offer":
      return (
        typeof value.name === "string" &&
        value.name.length > 0 &&
        value.name.length <= 256 &&
        Number.isSafeInteger(value.size) &&
        Number(value.size) >= 0
      );
    case "accept":
    case "decline":
    case "cancel":
    case "retry":
      return true;
    case "start":
      return (
        typeof value.offerId === "string" &&
        /^[a-f0-9]{32}$/.test(value.offerId)
      );
    case "end":
      return (
        typeof value.digest === "string" && /^[a-f0-9]{64}$/.test(value.digest)
      );
    case "ack":
      return (
        Number.isSafeInteger(value.bytes) &&
        Number(value.bytes) >= 0 &&
        typeof value.complete === "boolean"
      );
    default:
      return false;
  }
}

export const encoder = new TextEncoder();
export const decoder = new TextDecoder("utf-8", { fatal: true });
export function controlPacket(value: Control): Uint8Array<ArrayBuffer> {
  const json = encoder.encode(JSON.stringify(value));
  const bytes = new Uint8Array(1 + json.length);
  bytes.set(json, 1);
  return bytes;
}
export function dataPacket(
  id: string,
  offset: number,
  data: Uint8Array,
): Uint8Array<ArrayBuffer> {
  const bytes = new Uint8Array(25 + data.length);
  bytes[0] = 1;
  for (let i = 0; i < 16; i++)
    bytes[1 + i] = Number.parseInt(id.slice(i * 2, i * 2 + 2), 16);
  new DataView(bytes.buffer).setBigUint64(17, BigInt(offset));
  bytes.set(data, 25);
  return bytes;
}
export function hex(bytes: Uint8Array): string {
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join(
    "",
  );
}
export function id(): string {
  return hex(crypto.getRandomValues(new Uint8Array(16)));
}
export function safeName(name: string): string {
  return (
    Array.from(name, (character) =>
      character.charCodeAt(0) < 32 ||
      character.charCodeAt(0) === 127 ||
      '/\\:*?"<>|'.includes(character)
        ? "_"
        : character,
    )
      .join("")
      .replace(/[. ]+$/g, "")
      .slice(0, 200) || "file"
  );
}
