// 订阅 Rust 推来的状态，并在挂载时主动取一次当前状态。

import type { UnlistenFn } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";

import { type Bridge, bridge, run, toBridgeError } from "@/lib/bridge";
import { messageFor } from "@/lib/messages";
import { SnapshotOrder } from "@/lib/snapshot-order";
import type { Snapshot } from "@/lib/types";

export interface SnapshotState {
  /** 还没拿到任何状态时为 null。 */
  snapshot: Snapshot | null;
  /** 取初始状态失败时给用户看的一句话。 */
  loadError: string | null;
}

interface BoundState {
  source: Bridge;
  snapshot: Snapshot | null;
  initialFailure: string | null;
  subscriptionFailure: string | null;
}

function empty(source: Bridge): BoundState {
  return {
    source,
    snapshot: null,
    initialFailure: null,
    subscriptionFailure: null,
  };
}

export function useSnapshot(source: Bridge = bridge): SnapshotState {
  const [state, setState] = useState<BoundState>(() => empty(source));

  useEffect(() => {
    let active = true;
    let unlisten: UnlistenFn | undefined;
    const order = new SnapshotOrder();
    let current = empty(source);
    setState(current);

    const apply = (next: Snapshot) => {
      if (!active || !order.accept(next)) return;
      current = { ...current, snapshot: next, initialFailure: null };
      setState(current);
    };

    const start = async () => {
      try {
        const stop = await run(() => source.subscribe(apply));
        if (!active) {
          stop();
          return;
        }
        unlisten = stop;
      } catch (error: unknown) {
        if (!active) return;
        // 仍可读取当前名单，但不能把一次 RPC 成功当作后续订阅可用。
        current = {
          ...current,
          subscriptionFailure: toBridgeError(error).code,
        };
        setState(current);
      }
      if (!active) return;
      try {
        // 先装监听再取快照，消除“捕获初始状态后、监听安装前”的遗漏窗口。
        apply(await run(() => source.snapshot()));
      } catch (error: unknown) {
        if (!active || current.snapshot !== null) return;
        current = { ...current, initialFailure: toBridgeError(error).code };
        setState(current);
      }
    };
    void start();

    return () => {
      active = false;
      unlisten?.();
    };
  }, [source]);

  // 新来源尚未完成 effect 时就隐藏旧来源的账户与错误，不能等下一次推送来清空。
  const visible = state.source === source ? state : empty(source);
  const failureCode = visible.subscriptionFailure ?? visible.initialFailure;
  return {
    snapshot: visible.snapshot,
    loadError: failureCode
      ? messageFor(toBridgeError({ code: failureCode }))
      : null,
  };
}
