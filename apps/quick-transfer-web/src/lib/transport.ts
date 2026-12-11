import { codeFor, delay, QuickError, request } from "./api";
import { base64, type Cipher, unbase64 } from "./crypto";
import {
  decoder,
  encoder,
  type Frame,
  type FrameKind,
  isPoll,
  type Session,
} from "./protocol";

export type Mode = "connecting" | "direct" | "relay";
interface Events {
  mode(mode: Mode): void;
  paired(seconds: number, paired: boolean): void;
  data(bytes: Uint8Array<ArrayBuffer>): Promise<void>;
  error(code: string): void;
}
type Signal =
  | { type: "description"; value: RTCSessionDescriptionInit }
  | { type: "candidate"; value: RTCIceCandidateInit }
  | { type: "fallback" };

/** HTTP 负责配对和协商；文件优先走有序 WebRTC，必要时用同一套密文分块中转。 */
export class Transport {
  mode: Mode = "connecting";
  private readonly lifetime = new AbortController();
  private pc: RTCPeerConnection | null = null;
  private channel: RTCDataChannel | null = null;
  private candidates: RTCIceCandidateInit[] = [];
  private paired: boolean;
  private started = false;
  private sequence = 0;
  private cursor = 0;
  private queue: Frame[] = [];
  private sending = false;
  private failure: string | null = null;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private processing = Promise.resolve();
  private connection: Promise<void> | null = null;
  private readonly path: string;

  constructor(
    readonly session: Session,
    private readonly cipher: Cipher,
    private readonly events: Events,
  ) {
    this.paired = session.paired;
    this.path = `/v1/quick/rooms/${session.roomId}/peers/${session.role}`;
  }
  start() {
    if (this.started) return;
    this.started = true;
    if (this.paired) this.beginConnect();
    void this.poll().catch((error) => this.fail(codeFor(error)));
  }
  private fail(code: string) {
    if (this.lifetime.signal.aborted || this.failure) return;
    this.failure = code;
    this.events.error(code);
  }
  private async poll() {
    let failures = 0;
    while (!this.lifetime.signal.aborted) {
      try {
        const value = await request(
          `${this.path}?after=${this.cursor}&paired=${this.paired}`,
          "GET",
          undefined,
          this.lifetime.signal,
        );
        if (!isPoll(value)) throw new QuickError("QUICK_INVALID");
        failures = 0;
        this.events.paired(value.expiresInSeconds, value.paired);
        if (value.paired && !this.paired) {
          this.paired = true;
          this.beginConnect();
        }
        for (const frame of value.frames) {
          if (frame.sequence <= this.cursor) continue;
          if (frame.sequence !== this.cursor + 1)
            throw new QuickError("QUICK_CONFLICT");
          await this.receive(unbase64(frame.payload), frame.kind);
          this.cursor = frame.sequence;
        }
      } catch (error) {
        const code = codeFor(error);
        if (this.lifetime.signal.aborted) return;
        if (code === "QUICK_BACKPRESSURE") {
          // 代理断线后旧轮询可能尚未释放，等它结束，不创建更多并行等待者。
          await delay(1000, this.lifetime.signal);
          continue;
        }
        if (code !== "QUICK_CONNECTION" || ++failures >= 4) throw error;
        await delay(Math.min(3000, failures * 500), this.lifetime.signal);
      }
    }
  }
  private async connect() {
    this.timer = setTimeout(() => {
      void this.fallback().catch((error) => this.fail(codeFor(error)));
    }, 7000);
    if (typeof RTCPeerConnection !== "function") {
      await this.fallback();
      return;
    }
    const config = (await request(
      "/v1/quick/config",
      "GET",
      undefined,
      this.lifetime.signal,
      6000,
    )) as { stunUrls?: unknown };
    if (
      !config ||
      !Array.isArray(config.stunUrls) ||
      config.stunUrls.length > 4 ||
      !config.stunUrls.every(
        (url) => typeof url === "string" && /^stuns?:[^@/?#\s]+$/.test(url),
      )
    )
      throw new QuickError("QUICK_INVALID");
    if (this.mode === "relay" || this.lifetime.signal.aborted) return;
    // STUN 只做公网候选发现；文件不经过 STUN，无法打洞时走本站的密文中转。
    this.pc = new RTCPeerConnection({
      iceServers: config.stunUrls.map((url) => ({ urls: url })),
    });
    this.pc.onicecandidate = (event) => {
      if (event.candidate && this.mode !== "relay")
        void this.signal({
          type: "candidate",
          value: event.candidate.toJSON(),
        }).catch((error) => this.fail(codeFor(error)));
    };
    this.pc.onconnectionstatechange = () => {
      if (
        this.pc &&
        ["failed", "disconnected", "closed"].includes(this.pc.connectionState)
      )
        void this.fallback().catch((error) => this.fail(codeFor(error)));
    };
    this.pc.ondatachannel = (event) => this.bind(event.channel);
    if (this.session.role === "sender") {
      this.bind(this.pc.createDataChannel("assemble-quick", { ordered: true }));
      const offer = await this.pc.createOffer();
      await this.pc.setLocalDescription(offer);
      await this.signal({ type: "description", value: offer });
    }
  }
  private beginConnect() {
    this.connection ??= this.connect().catch(() => this.fallback());
    void this.connection.catch((error) => this.fail(codeFor(error)));
  }
  private bind(channel: RTCDataChannel) {
    if (this.channel && this.channel !== channel) {
      channel.close();
      return;
    }
    this.channel = channel;
    channel.binaryType = "arraybuffer";
    channel.bufferedAmountLowThreshold = 64 * 1024;
    channel.onopen = () => {
      if (this.mode === "relay" || this.lifetime.signal.aborted) return;
      clearTimeout(this.timer);
      this.mode = "direct";
      this.events.mode(this.mode);
    };
    channel.onmessage = (event) => {
      if (
        !(event.data instanceof ArrayBuffer) ||
        event.data.byteLength > 65536
      ) {
        this.fail("QUICK_INVALID");
        return;
      }
      void this.receive(new Uint8Array(event.data), "data").catch((error) =>
        this.fail(codeFor(error)),
      );
    };
    channel.onerror = channel.onclose = () => {
      void this.fallback().catch((error) => this.fail(codeFor(error)));
    };
  }
  private receive(
    bytes: Uint8Array<ArrayBuffer>,
    kind: FrameKind,
  ): Promise<void> {
    const next = this.processing.then(async () => {
      if (this.lifetime.signal.aborted) return;
      const plain = await this.cipher.decrypt(bytes, kind);
      if (!plain || this.lifetime.signal.aborted) return;
      if (kind === "data") {
        await this.events.data(plain);
        return;
      }
      let value: Signal;
      try {
        value = JSON.parse(decoder.decode(plain)) as Signal;
      } catch {
        throw new QuickError("QUICK_INVALID");
      }
      await this.handleSignal(value);
    });
    this.processing = next.catch(() => {});
    return next;
  }
  private async handleSignal(signal: Signal) {
    if (!signal || typeof signal !== "object")
      throw new QuickError("QUICK_INVALID");
    if (signal.type === "fallback") {
      await this.fallback(false);
      return;
    }
    // 公网配置请求可能慢于对端的 SDP；先等本端初始化，不能丢掉已收到的协商。
    await this.connection;
    if (this.mode === "relay" || !this.pc) return;
    try {
      if (signal.type === "description") {
        const expected = this.session.role === "receiver" ? "offer" : "answer";
        if (
          signal.value?.type !== expected ||
          typeof signal.value.sdp !== "string" ||
          signal.value.sdp.length > 48000
        )
          throw new QuickError("QUICK_INVALID");
        await this.pc.setRemoteDescription(signal.value);
        for (const candidate of this.candidates.splice(0))
          await this.pc.addIceCandidate(candidate);
        if (expected === "offer") {
          const answer = await this.pc.createAnswer();
          await this.pc.setLocalDescription(answer);
          await this.signal({ type: "description", value: answer });
        }
      } else if (signal.type === "candidate") {
        if (
          !signal.value ||
          typeof signal.value.candidate !== "string" ||
          signal.value.candidate.length > 8192
        )
          throw new QuickError("QUICK_INVALID");
        if (this.pc.remoteDescription)
          await this.pc.addIceCandidate(signal.value);
        else if (this.candidates.length < 64)
          this.candidates.push(signal.value);
        else throw new QuickError("QUICK_INVALID");
      } else throw new QuickError("QUICK_INVALID");
    } catch {
      await this.fallback();
    }
  }
  private async signal(signal: Signal) {
    const bytes = await this.cipher.encrypt(
      encoder.encode(JSON.stringify(signal)),
      "signal",
    );
    await this.enqueue(bytes, "signal");
  }
  get chunkBytes(): number {
    const max = this.pc?.sctp?.maxMessageSize;
    return this.mode === "direct" && max && Number.isFinite(max) && max > 62
      ? Math.min(16 * 1024, Math.floor(max) - 62)
      : 16 * 1024;
  }
  async fallback(notify = true) {
    if (this.mode === "relay" || this.lifetime.signal.aborted) return;
    this.mode = "relay";
    clearTimeout(this.timer);
    this.channel?.close();
    this.pc?.close();
    if (notify && this.paired) await this.signal({ type: "fallback" });
    this.events.mode(this.mode);
  }
  private async enqueue(bytes: Uint8Array, kind: FrameKind) {
    while (this.queue.length >= 32 && !this.failure)
      await delay(20, this.lifetime.signal);
    if (this.failure) throw new QuickError(this.failure);
    if (this.lifetime.signal.aborted) throw new QuickError("QUICK_CLOSED");
    this.queue.push({
      sequence: ++this.sequence,
      kind,
      payload: base64(bytes),
    });
    if (!this.sending)
      void this.drain().catch((error) => this.fail(codeFor(error)));
  }
  private async drain() {
    this.sending = true;
    try {
      while (this.queue.length) {
        const frames = this.queue.slice(0, 8);
        const deadline = Date.now() + 60000;
        for (;;) {
          try {
            await request(
              `${this.path}/messages`,
              "POST",
              { frames },
              this.lifetime.signal,
            );
            break;
          } catch (error) {
            if (
              ![
                "QUICK_BACKPRESSURE",
                "QUICK_CONNECTION",
                "QUICK_UNAVAILABLE",
              ].includes(codeFor(error)) ||
              Date.now() >= deadline
            )
              throw error;
            await delay(200, this.lifetime.signal);
          }
        }
        this.queue.splice(0, frames.length);
      }
    } finally {
      this.sending = false;
    }
  }
  async send(bytes: Uint8Array<ArrayBuffer>) {
    const encrypted = await this.cipher.encrypt(bytes, "data");
    if (this.mode === "direct" && this.channel?.readyState === "open") {
      const channel = this.channel;
      try {
        const max = this.pc?.sctp?.maxMessageSize;
        if (max && Number.isFinite(max) && encrypted.byteLength > max)
          throw new QuickError("QUICK_CONNECTION");
        if (channel.bufferedAmount > 256 * 1024) await this.lowBuffer(channel);
        channel.send(encrypted.buffer);
        return;
      } catch {
        await this.fallback();
      }
    }
    if (this.mode === "connecting") throw new QuickError("QUICK_NOT_READY");
    await this.enqueue(encrypted, "data");
  }
  private lowBuffer(channel: RTCDataChannel): Promise<void> {
    return new Promise((resolve, reject) => {
      const finish = (error?: Error) => {
        clearTimeout(timer);
        channel.removeEventListener("bufferedamountlow", ready);
        channel.removeEventListener("close", closed);
        this.lifetime.signal.removeEventListener("abort", closed);
        if (error) reject(error);
        else resolve();
      };
      const ready = () => finish();
      const closed = () => finish(new QuickError("QUICK_CONNECTION"));
      const timer = setTimeout(closed, 8000);
      channel.addEventListener("bufferedamountlow", ready, { once: true });
      channel.addEventListener("close", closed, { once: true });
      this.lifetime.signal.addEventListener("abort", closed, { once: true });
      if (channel.readyState !== "open") closed();
      else if (channel.bufferedAmount <= channel.bufferedAmountLowThreshold)
        ready();
    });
  }
  async flush() {
    while (this.sending || this.queue.length) {
      if (this.failure) throw new QuickError(this.failure);
      await delay(20, this.lifetime.signal);
    }
  }
  close() {
    if (this.lifetime.signal.aborted) return;
    this.lifetime.abort();
    clearTimeout(this.timer);
    this.channel?.close();
    this.pc?.close();
    this.queue = [];
    this.cipher.destroy();
    // keepalive 只撤销本次短期会话；页面消失时不能依赖垃圾回收清理服务端资源。
    void fetch(this.path, {
      method: "DELETE",
      credentials: "same-origin",
      redirect: "error",
      keepalive: true,
      headers: { "x-assemble-quick": "1" },
      referrerPolicy: "no-referrer",
    }).catch(() => {});
  }
}
