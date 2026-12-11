import { sha256 } from "@noble/hashes/sha2.js";
import { codeFor, openSession, QuickError } from "./api";
import { base64, Cipher, invitationProof } from "./crypto";
import {
  CHUNK_BYTES,
  type Control,
  controlPacket,
  dataPacket,
  decoder,
  hex,
  id,
  isControl,
  type Offer,
  type Role,
  type Session,
} from "./protocol";
import { chooseTarget, type Sink, type Target } from "./sink";
import { type Mode, Transport } from "./transport";

export type Phase =
  | "welcome"
  | "creating"
  | "waiting"
  | "connecting"
  | "offered"
  | "sending"
  | "receiving"
  | "complete"
  | "declined"
  | "cancelled"
  | "error";
export interface View {
  role: Role | null;
  phase: Phase;
  mode: Mode;
  paired: boolean;
  file: Offer | null;
  invite: string | null;
  expires: number;
  bytes: number;
  rate: number;
  download: string | null;
  error: string | null;
}
export const initialView = (): View => ({
  role: null,
  phase: "welcome",
  mode: "connecting",
  paired: false,
  file: null,
  invite: null,
  expires: 600,
  bytes: 0,
  rate: 0,
  download: null,
  error: null,
});

interface Incoming {
  id: string;
  sink: Sink;
  hash: ReturnType<typeof sha256.create>;
  bytes: number;
  chunks: number;
}
interface Waiter {
  resolve(): void;
  reject(error: Error): void;
  check(): boolean;
}

/** 文件规则独立于 React，接收完成以摘要校验和实际保存成功为准。 */
export class QuickTransfer {
  view: View = initialView();
  private lifetime = new AbortController();
  private transport: Transport | null = null;
  private selected: File | null = null;
  private announced = false;
  private offer: Offer | null = null;
  private target: Target | null = null;
  private incoming: Incoming | null = null;
  private flow = 0;
  private sending = false;
  private accepted = false;
  private ack = { id: "", bytes: 0, complete: false, retry: false };
  private waiters = new Set<Waiter>();
  private lastProgress = { at: 0, bytes: 0 };
  private saved = false;

  constructor(
    private readonly changed: (view: View) => void,
    private readonly pickTarget: (
      offer: Offer,
    ) => Promise<Target> = chooseTarget,
  ) {}

  private update(patch: Partial<View>) {
    if (this.lifetime.signal.aborted) return;
    this.view = { ...this.view, ...patch };
    this.changed(this.view);
  }
  private progress(bytes: number, force = false) {
    const now = performance.now();
    if (!force && now - this.lastProgress.at < 100) return;
    const elapsed = (now - this.lastProgress.at) / 1000;
    const rate =
      elapsed > 0 && bytes >= this.lastProgress.bytes
        ? (bytes - this.lastProgress.bytes) / elapsed
        : 0;
    this.lastProgress = { at: now, bytes };
    this.update({ bytes, rate });
  }
  private notify(error?: Error) {
    for (const waiter of this.waiters) {
      if (error) waiter.reject(error);
      else if (waiter.check()) waiter.resolve();
    }
  }
  private waitAck(
    dataId: string,
    bytes: number,
    complete: boolean,
    ms = 20000,
  ): Promise<void> {
    if (this.ack.id === dataId && this.ack.retry)
      return Promise.reject(new QuickError("QUICK_RESTART"));
    const check = () =>
      this.ack.id === dataId &&
      this.ack.bytes >= bytes &&
      (!complete || this.ack.complete);
    if (check()) return Promise.resolve();
    return new Promise((resolve, reject) => {
      const finish = (error?: Error) => {
        clearTimeout(timer);
        this.waiters.delete(waiter);
        if (error) reject(error);
        else resolve();
      };
      const waiter: Waiter = {
        check,
        resolve: () => finish(),
        reject: (error) => finish(error),
      };
      const timer = setTimeout(
        () => finish(new QuickError("QUICK_CONNECTION")),
        ms,
      );
      this.waiters.add(waiter);
    });
  }
  async select(file: File) {
    if (
      ["creating", "connecting", "offered", "sending", "receiving"].includes(
        this.view.phase,
      )
    )
      return;
    if (!Number.isSafeInteger(file.size) || file.name.length > 256) {
      this.fail("QUICK_INVALID");
      return;
    }
    this.selected = file;
    this.flow++;
    this.offer = { type: "offer", id: id(), name: file.name, size: file.size };
    this.announced = false;
    this.accepted = false;
    this.lastProgress = { at: performance.now(), bytes: 0 };
    this.update({ file: this.offer, bytes: 0, rate: 0, error: null });
    if (
      this.transport &&
      this.view.phase !== "error" &&
      this.view.paired &&
      this.transport.mode !== "connecting"
    ) {
      await this.announce();
      return;
    }
    this.transport?.close();
    this.transport = null;
    this.update({
      role: "sender",
      phase: "creating",
      mode: "connecting",
      paired: false,
      invite: null,
    });
    const secret = crypto.getRandomValues(new Uint8Array(32));
    try {
      const session = await openSession(
        invitationProof(secret),
        this.lifetime.signal,
      );
      const invite = `${location.origin}/quick/#${session.roomId}.${base64(secret)}`;
      await this.bind(session, secret);
      this.update({ phase: "waiting", invite });
    } catch (error) {
      this.fail(codeFor(error));
    } finally {
      secret.fill(0);
    }
  }
  async join(room: string, secret: Uint8Array<ArrayBuffer>) {
    this.update({ role: "receiver", phase: "connecting" });
    try {
      const session = await openSession(
        invitationProof(secret),
        this.lifetime.signal,
        room,
      );
      await this.bind(session, secret);
    } catch (error) {
      this.fail(codeFor(error));
    } finally {
      secret.fill(0);
    }
  }
  private async bind(session: Session, secret: Uint8Array<ArrayBuffer>) {
    const cipher = new Cipher(session.roomId, session.role);
    await cipher.initialize(secret);
    if (this.lifetime.signal.aborted) {
      cipher.destroy();
      return;
    }
    this.update({ paired: session.paired, expires: session.expiresInSeconds });
    this.transport = new Transport(session, cipher, {
      mode: (mode) => {
        this.update({ mode });
        if (mode !== "connecting") {
          if (["creating", "connecting", "waiting"].includes(this.view.phase))
            this.update({ phase: "waiting" });
          if (session.role === "sender" && !this.announced)
            void this.announce().catch((error) => this.fail(codeFor(error)));
        }
      },
      paired: (expires, paired) => this.update({ expires, paired }),
      data: (bytes) => this.receive(bytes),
      error: (code) => this.fail(code),
    });
    this.transport.start();
  }
  private async control(control: Control) {
    if (!this.transport) throw new QuickError("QUICK_CLOSED");
    await this.transport.send(controlPacket(control));
  }
  private async announce() {
    if (
      !this.offer ||
      this.announced ||
      !this.transport ||
      this.transport.mode === "connecting"
    )
      return;
    this.announced = true;
    this.update({ phase: "offered" });
    await this.control(this.offer);
  }
  async accept() {
    if (
      !this.offer ||
      this.view.role !== "receiver" ||
      this.view.phase !== "offered"
    )
      return;
    const offer = this.offer;
    try {
      // 选择目标发生在任何网络等待之前，保留按钮点击的用户激活。
      const target = await this.pickTarget(offer);
      if (this.offer?.id !== offer.id || this.lifetime.signal.aborted) return;
      this.target = target;
      this.accepted = true;
      this.update({ phase: "receiving", error: null, bytes: 0, rate: 0 });
      await this.control({ type: "accept", id: offer.id });
    } catch (error) {
      const code = codeFor(error);
      if (code !== "QUICK_CANCELLED") this.update({ error: code });
    }
  }
  async decline() {
    if (!this.offer) return;
    await this.control({ type: "decline", id: this.offer.id });
    this.update({ phase: "declined" });
  }
  private async receive(bytes: Uint8Array<ArrayBuffer>) {
    if (this.lifetime.signal.aborted) return;
    if (bytes[0] === 1) {
      await this.chunk(bytes);
      return;
    }
    if (bytes[0] !== 0) throw new QuickError("QUICK_INVALID");
    let value: unknown;
    try {
      value = JSON.parse(decoder.decode(bytes.subarray(1)));
    } catch {
      throw new QuickError("QUICK_INVALID");
    }
    if (!isControl(value)) throw new QuickError("QUICK_INVALID");
    switch (value.type) {
      case "offer": {
        if (this.view.role !== "receiver")
          throw new QuickError("QUICK_INVALID");
        if (this.view.download && !this.saved) {
          await this.control({ type: "decline", id: value.id });
          this.update({ error: "QUICK_SAVE_FIRST" });
          return;
        }
        if (this.incoming) await this.incoming.sink.abort();
        if (this.view.download) URL.revokeObjectURL(this.view.download);
        this.incoming = null;
        this.target = null;
        this.offer = value;
        this.accepted = false;
        this.saved = false;
        this.update({
          phase: "offered",
          file: value,
          bytes: 0,
          rate: 0,
          download: null,
          error: null,
        });
        return;
      }
      case "accept":
        if (
          this.view.role === "sender" &&
          this.view.phase === "offered" &&
          value.id === this.offer?.id &&
          !this.sending
        )
          void this.sendFile().catch((error) => this.fail(codeFor(error)));
        return;
      case "decline":
        if (value.id === this.offer?.id) {
          this.flow++;
          this.notify(new QuickError("QUICK_CANCELLED"));
          this.update({ phase: "declined" });
        }
        return;
      case "cancel":
        if (value.id === this.offer?.id) await this.cancel(false);
        return;
      case "retry":
        if (this.view.role === "sender" && value.id === this.ack.id) {
          this.ack.retry = true;
          this.notify(new QuickError("QUICK_RESTART"));
        }
        return;
      case "start": {
        if (
          this.view.role !== "receiver" ||
          !this.accepted ||
          !this.target ||
          value.offerId !== this.offer?.id
        )
          return;
        if (this.incoming) await this.incoming.sink.abort();
        this.incoming = {
          id: value.id,
          sink: await this.target.open(),
          bytes: 0,
          chunks: 0,
          hash: sha256.create(),
        };
        this.lastProgress = { at: performance.now(), bytes: 0 };
        this.update({ phase: "receiving", bytes: 0, rate: 0 });
        return;
      }
      case "end": {
        const incoming = this.incoming;
        if (!incoming || incoming.id !== value.id) return;
        if (incoming.bytes !== this.offer?.size) {
          await this.control({ type: "retry", id: value.id });
          return;
        }
        if (hex(incoming.hash.digest()) !== value.digest) {
          await incoming.sink.abort();
          this.incoming = null;
          throw new QuickError("QUICK_INTEGRITY");
        }
        const download = await incoming.sink.finish();
        if (this.incoming !== incoming || this.lifetime.signal.aborted) {
          if (download) URL.revokeObjectURL(download);
          return;
        }
        this.incoming = null;
        this.progress(incoming.bytes, true);
        this.update({ phase: "complete", download, rate: 0 });
        await this.control({
          type: "ack",
          id: value.id,
          bytes: incoming.bytes,
          complete: true,
        });
        return;
      }
      case "ack":
        if (
          this.view.role === "sender" &&
          value.id === this.ack.id &&
          this.offer &&
          value.bytes <= this.offer.size
        ) {
          this.ack.bytes = Math.max(this.ack.bytes, value.bytes);
          this.ack.complete ||= value.complete;
          this.progress(this.ack.bytes);
          this.notify();
        }
    }
  }
  private async chunk(packet: Uint8Array<ArrayBuffer>) {
    if (
      packet.length <= 25 ||
      packet.length > CHUNK_BYTES + 25 ||
      this.view.role !== "receiver"
    )
      throw new QuickError("QUICK_INVALID");
    const incoming = this.incoming;
    if (!incoming || incoming.id !== hex(packet.subarray(1, 17))) return;
    const position = new DataView(
      packet.buffer,
      packet.byteOffset,
      packet.byteLength,
    ).getBigUint64(17);
    if (position > BigInt(Number.MAX_SAFE_INTEGER))
      throw new QuickError("QUICK_INTEGRITY");
    const offset = Number(position);
    if (offset < incoming.bytes) return;
    const bytes = packet.slice(25);
    if (
      offset !== incoming.bytes ||
      !this.offer ||
      offset + bytes.length > this.offer.size
    )
      throw new QuickError("QUICK_INTEGRITY");
    try {
      await incoming.sink.write(bytes);
    } catch (error) {
      if (this.incoming !== incoming) return;
      throw error;
    }
    if (this.incoming !== incoming || this.lifetime.signal.aborted) return;
    incoming.hash.update(bytes);
    incoming.bytes += bytes.length;
    incoming.chunks++;
    this.progress(incoming.bytes);
    if (incoming.chunks % 16 === 0 || incoming.bytes === this.offer.size)
      await this.control({
        type: "ack",
        id: incoming.id,
        bytes: incoming.bytes,
        complete: false,
      });
  }
  private async sendFile() {
    const file = this.selected;
    const offer = this.offer;
    const transport = this.transport;
    if (!file || !offer || !transport) return;
    const flow = this.flow;
    this.sending = true;
    this.update({ phase: "sending", error: null });
    try {
      for (let attempt = 0; attempt < 2; attempt++) {
        const startedDirect = transport.mode === "direct";
        const dataId = id();
        this.ack = { id: dataId, bytes: 0, complete: false, retry: false };
        this.lastProgress = { at: performance.now(), bytes: 0 };
        this.update({ bytes: 0, rate: 0 });
        try {
          await this.control({ type: "start", offerId: offer.id, id: dataId });
          const hash = sha256.create();
          const chunkBytes = Math.min(CHUNK_BYTES, transport.chunkBytes);
          for (
            let offset = 0, chunks = 0;
            offset < file.size;
            offset += chunkBytes
          ) {
            if (flow !== this.flow || this.lifetime.signal.aborted) return;
            if (startedDirect && transport.mode === "relay")
              throw new QuickError("QUICK_RESTART");
            const bytes = new Uint8Array(
              await file.slice(offset, offset + chunkBytes).arrayBuffer(),
            );
            if (flow !== this.flow) return;
            hash.update(bytes);
            await transport.send(dataPacket(dataId, offset, bytes));
            if (++chunks % 32 === 0)
              await this.waitAck(dataId, offset + bytes.length, false);
          }
          if (flow !== this.flow) return;
          if (startedDirect && transport.mode === "relay")
            throw new QuickError("QUICK_RESTART");
          await this.control({
            type: "end",
            id: dataId,
            digest: hex(hash.digest()),
          });
          await transport.flush();
          await this.waitAck(dataId, file.size, true, 45000);
          if (flow !== this.flow) return;
          this.progress(file.size, true);
          this.update({ phase: "complete", rate: 0 });
          return;
        } catch (error) {
          if (flow !== this.flow || this.lifetime.signal.aborted) return;
          if (
            attempt === 0 &&
            startedDirect &&
            ["QUICK_RESTART", "QUICK_CONNECTION"].includes(codeFor(error))
          ) {
            await transport.fallback();
            await transport.flush();
          } else throw error;
        }
      }
    } finally {
      this.sending = false;
    }
  }
  async cancel(notify = true) {
    this.flow++;
    this.notify(new QuickError("QUICK_CANCELLED"));
    const incoming = this.incoming;
    this.incoming = null;
    this.accepted = false;
    this.target = null;
    this.update({ phase: "cancelled", rate: 0 });
    // 先移除当前写入的归属，正在等待的 write 不会把主动取消改报成保存失败。
    if (incoming) await incoming.sink.abort();
    if (notify && this.offer)
      await this.control({ type: "cancel", id: this.offer.id });
  }
  markSaved() {
    this.saved = true;
    this.update({ error: null });
  }
  fail(code: string) {
    if (code === "QUICK_CLOSED" || this.lifetime.signal.aborted) return;
    this.flow++;
    this.notify(new QuickError(code));
    if (this.incoming) void this.incoming.sink.abort();
    this.incoming = null;
    this.accepted = false;
    this.target = null;
    this.selected = null;
    const transport = this.transport;
    this.transport = null;
    transport?.close();
    this.update({ phase: "error", error: code, rate: 0, invite: null });
  }
  close() {
    this.flow++;
    this.notify(new QuickError("QUICK_CLOSED"));
    this.lifetime.abort();
    if (this.incoming) void this.incoming.sink.abort();
    this.incoming = null;
    this.transport?.close();
    this.transport = null;
    this.selected = null;
    this.target = null;
    if (this.view.download) URL.revokeObjectURL(this.view.download);
  }
}
