// 订阅 Rust 推来的状态，并在挂载时主动取一次当前状态。

import type { UnlistenFn } from "@tauri-apps/api/event";
import { useCallback, useEffect, useRef, useState } from "react";

import { type Bridge, bridge, run, toBridgeError } from "@/lib/bridge";
import { desktopStartup } from "@/lib/desktop-startup";
import { messageFor } from "@/lib/messages";
import { SnapshotOrder } from "@/lib/snapshot-order";
import type { Snapshot } from "@/lib/types";

export interface SnapshotState {
  /** 还没拿到任何状态时为 null。 */
  snapshot: Snapshot | null;
  /** 取初始状态失败时给用户看的一句话。 */
  loadError: string | null;
  retry: () => void;
  cancel: () => void;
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
  const [attempt, setAttempt] = useState(0);
  const owner = useRef<{
    source: Bridge;
    dispose: () => void;
    cancel: () => void;
  } | null>(null);
  const retry = useCallback(() => {
    owner.current?.dispose();
    setState(empty(source));
    setAttempt((value) => value + 1);
  }, [source]);
  const cancel = useCallback(() => {
    if (owner.current?.source === source) owner.current.cancel();
  }, [source]);

  useEffect(() => {
    let active = true;
    let unlisten: UnlistenFn | undefined;
    const controller = new AbortController();
    let subscriptionTimedOut = false;
    const order = new SnapshotOrder();
    let current = empty(source);
    setState(current);

    const apply = (next: Snapshot, event = false) => {
      if (!active || !order.accept(next)) return;
      current = {
        ...current,
        snapshot: next,
        initialFailure: null,
        subscriptionFailure: event ? null : current.subscriptionFailure,
      };
      setState(current);
    };

    const dispose = () => {
      active = false;
      controller.abort();
      unlisten?.();
      unlisten = undefined;
    };
    const mine = {
      source,
      attempt,
      dispose,
      cancel: () => {
        if (!active || current.snapshot !== null) return;
        dispose();
        current = {
          ...current,
          initialFailure: "DESKTOP_STATE_CANCELLED",
          subscriptionFailure: null,
        };
        setState(current);
      },
    };
    owner.current = mine;
    const read = async () => {
      try {
        apply(
          await desktopStartup(
            run(() => source.snapshot()),
            controller.signal,
            8_000,
          ),
        );
      } catch (error) {
        if (!active || current.snapshot !== null) return;
        current = { ...current, initialFailure: toBridgeError(error).code };
        setState(current);
      }
    };
    const start = async () => {
      try {
        const installing = run(() =>
          source.subscribe(
            (next) => apply(next, true),
            (error) => {
              if (!active) return;
              current = { ...current, subscriptionFailure: error.code };
              setState(current);
            },
          ),
        ).then((stop) => {
          if (!active) {
            stop();
            return;
          }
          unlisten = stop;
          if (subscriptionTimedOut) {
            current = { ...current, subscriptionFailure: null };
            setState(current);
            void read();
          }
        });
        await desktopStartup(installing, controller.signal, 3_000);
      } catch (error: unknown) {
        if (!active) return;
        subscriptionTimedOut = true;
        // 仍可读取当前名单，但不能把一次 RPC 成功当作后续订阅可用。
        current = {
          ...current,
          subscriptionFailure: toBridgeError(error).code,
        };
        setState(current);
      }
      if (!active) return;
      // 正常先装监听再读取；监听卡住时有限等待，迟到安装后再补读一次。
      await read();
    };
    void start();

    return () => {
      dispose();
      if (owner.current === mine) owner.current = null;
    };
  }, [source, attempt]);

  // 新来源尚未完成 effect 时就隐藏旧来源的账户与错误，不能等下一次推送来清空。
  const visible = state.source === source ? state : empty(source);
  const failureCode = visible.subscriptionFailure ?? visible.initialFailure;
  return {
    snapshot: visible.snapshot,
    loadError: failureCode
      ? messageFor(toBridgeError({ code: failureCode }))
      : null,
    retry,
    cancel,
  };
}
