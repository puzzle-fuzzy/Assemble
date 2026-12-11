// 把 RPC 与事件逐步放行，确定地重现真实窗口启动时的传输乱序。
import { afterEach, expect, test } from "bun:test";
import { act, StrictMode, useEffect, useState } from "react";
import { App } from "@/App";
import { useSnapshot } from "@/hooks/use-snapshot";
import { BridgeError, type UnlistenFn } from "@/lib/bridge";
import type { Snapshot } from "@/lib/types";
import { SendPanel } from "@/SendPanel";
import { cleanup, render, text } from "@/test-support/dom";
import { FakeBridge, snapshot } from "@/test-support/fakes";

afterEach(cleanup);

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
}

class ControlledBridge extends FakeBridge {
  reads: ReturnType<typeof deferred<Snapshot>>[] = [];
  subscriptions: {
    listener: (snapshot: Snapshot) => void;
    ready: ReturnType<typeof deferred<UnlistenFn>>;
    stops: number;
  }[] = [];

  override snapshot() {
    const read = deferred<Snapshot>();
    this.reads.push(read);
    return read.promise;
  }

  override subscribe(listener: (snapshot: Snapshot) => void) {
    const subscription = { listener, ready: deferred<UnlistenFn>(), stops: 0 };
    this.subscriptions.push(subscription);
    return subscription.ready.promise;
  }

  install(index = 0) {
    const subscription = this.subscriptions[index];
    if (!subscription) throw new Error("missing subscription");
    subscription.ready.resolve(() => {
      subscription.stops += 1;
    });
  }

  emit(next: Snapshot, index = 0) {
    this.subscriptions[index]?.listener(next);
  }
}

function SnapshotHarness({ source }: { source: ControlledBridge }) {
  const { snapshot: current, loadError } = useSnapshot(source);
  return (
    <div data-revision={current?.snapshotRevision}>
      <p>{current?.session.phase ?? "loading"}</p>
      <p>{current?.notice?.message}</p>
      {loadError ? <p role="alert">{loadError}</p> : null}
    </div>
  );
}

test("较新的退出事件之后，迟到的登录初始 RPC 不能让旧账户重新出现", async () => {
  const source = new ControlledBridge(snapshot());
  const view = await render(<SnapshotHarness source={source} />);
  await act(async () => source.install());
  await act(async () =>
    source.emit(Object.assign(snapshot(), { snapshotRevision: "2" })),
  );
  expect(text(view.host)).toBe("signedOut");
  await act(async () =>
    source.reads[0]?.resolve(
      Object.assign(snapshot({ phase: "signedIn" }), { snapshotRevision: "1" }),
    ),
  );
  expect(text(view.host)).toBe("signedOut");
});

test("监听安装之前不读取初始快照，安装期间的变化由之后的读取覆盖", async () => {
  const source = new ControlledBridge(snapshot());
  const view = await render(<SnapshotHarness source={source} />);
  expect(source.subscriptions).toHaveLength(1);
  expect(source.reads).toHaveLength(0);
  await act(async () => source.install());
  expect(source.reads).toHaveLength(1);
  await act(async () =>
    source.reads[0]?.resolve(
      snapshot({
        snapshotRevision: "7",
        notice: { kind: "info", message: "安装期间已变更" },
      }),
    ),
  );
  expect(text(view.host)).toContain("安装期间已变更");
});

test("事件以两种顺序到达都只采用较新修订，相等快照也不回放内容", async () => {
  for (const revisions of [
    ["2", "3"],
    ["3", "2"],
  ]) {
    const source = new ControlledBridge(snapshot());
    const view = await render(<SnapshotHarness source={source} />);
    await act(async () => source.install());
    await act(async () =>
      source.reads[0]?.resolve(snapshot({ snapshotRevision: "1" })),
    );
    for (const revision of revisions) {
      await act(async () =>
        source.emit(
          snapshot({
            snapshotRevision: revision,
            notice: { kind: "info", message: `状态${revision}` },
          }),
        ),
      );
    }
    await act(async () =>
      source.emit(
        snapshot({
          snapshotRevision: "3",
          notice: { kind: "info", message: "相同修订的迟到内容" },
        }),
      ),
    );
    expect(text(view.host)).toBe("signedOut状态3");
    await view.unmount();
  }
});

test("已有较新事件时，迟到的初始读取错误不能再显示加载失败", async () => {
  const source = new ControlledBridge(snapshot());
  const view = await render(<SnapshotHarness source={source} />);
  await act(async () => source.install());
  await act(async () => source.emit(snapshot({ snapshotRevision: "2" })));
  await act(async () =>
    source.reads[0]?.reject(
      new BridgeError("UNREACHABLE", "late initial failure"),
    ),
  );
  expect(text(view.host)).toBe("signedOut");
  expect(view.host.querySelector('[role="alert"]')).toBeNull();
});

test("初始读取失败后，新的有效事件清除初始错误", async () => {
  const source = new ControlledBridge(snapshot());
  const view = await render(<SnapshotHarness source={source} />);
  await act(async () => source.install());
  await act(async () =>
    source.reads[0]?.reject(new BridgeError("UNREACHABLE", "initial failure")),
  );
  expect(view.host.querySelector('[role="alert"]')).not.toBeNull();
  await act(async () => source.emit(snapshot({ snapshotRevision: "1" })));
  expect(view.host.querySelector('[role="alert"]')).toBeNull();
  expect(text(view.host)).toBe("signedOut");
});

test("订阅失败仍可读取当前状态，但 RPC 成功不能抹去订阅故障", async () => {
  const source = new ControlledBridge(snapshot());
  const view = await render(<SnapshotHarness source={source} />);
  await act(async () =>
    source.subscriptions[0]?.ready.reject(
      new BridgeError("UNREACHABLE", "listen failed"),
    ),
  );
  expect(source.reads).toHaveLength(1);
  await act(async () =>
    source.reads[0]?.resolve(snapshot({ snapshotRevision: "1" })),
  );
  expect(text(view.host)).toContain("signedOut");
  expect(view.host.querySelector('[role="alert"]')).not.toBeNull();
});

test("监听安装卡住时仍有界读取，迟到安装会补读并清掉订阅故障", async () => {
  const source = new ControlledBridge(snapshot());
  const view = await render(<SnapshotHarness source={source} />);
  await act(async () => new Promise((resolve) => setTimeout(resolve, 3_050)));
  expect(source.reads).toHaveLength(1);
  await act(async () =>
    source.reads[0]?.resolve(snapshot({ snapshotRevision: "1" })),
  );
  expect(text(view.host)).toContain("signedOut");
  expect(view.host.querySelector('[role="alert"]')).not.toBeNull();
  await act(async () => source.install());
  expect(source.reads).toHaveLength(2);
  await act(async () =>
    source.reads[1]?.resolve(snapshot({ snapshotRevision: "2" })),
  );
  expect(view.host.querySelector('[role="alert"]')).toBeNull();
});

function SwitchingHarness({
  source,
  register,
}: {
  source: ControlledBridge;
  register: (select: (next: ControlledBridge) => void) => void;
}) {
  const [current, select] = useState(source);
  useEffect(() => register(select), [register]);
  return <SnapshotHarness source={current} />;
}

test("切换来源立即隐藏旧账户和错误，旧回调不污染新来源的低修订", async () => {
  const first = new ControlledBridge(snapshot());
  const second = new ControlledBridge(snapshot());
  let select!: (next: ControlledBridge) => void;
  const view = await render(
    <SwitchingHarness
      source={first}
      register={(change) => {
        select = change;
      }}
    />,
  );
  await act(async () => first.install());
  await act(async () =>
    first.emit(
      snapshot({
        phase: "signedIn",
        snapshotRevision: "100",
        notice: { kind: "info", message: "旧账户资料" },
      }),
    ),
  );
  expect(text(view.host)).toContain("旧账户资料");
  await act(async () => select(second));
  expect(text(view.host)).toBe("loading");
  expect(first.subscriptions[0]?.stops).toBe(1);
  await act(async () =>
    first.reads[0]?.reject(new BridgeError("UNAUTHORIZED", "old source")),
  );
  await act(async () =>
    first.emit(snapshot({ phase: "signedIn", snapshotRevision: "999" })),
  );
  await act(async () => second.install());
  await act(async () =>
    second.reads[0]?.resolve(snapshot({ snapshotRevision: "0" })),
  );
  expect(text(view.host)).toBe("signedOut");
  expect(view.host.querySelector('[role="alert"]')).toBeNull();
});

test("切换来源会同时清空旧来源的订阅错误", async () => {
  const first = new ControlledBridge(snapshot());
  const second = new ControlledBridge(snapshot());
  let select!: (next: ControlledBridge) => void;
  const view = await render(
    <SwitchingHarness
      source={first}
      register={(change) => {
        select = change;
      }}
    />,
  );
  await act(async () =>
    first.subscriptions[0]?.ready.reject(
      new BridgeError("UNREACHABLE", "old subscription"),
    ),
  );
  await act(async () =>
    first.reads[0]?.resolve(
      snapshot({ phase: "signedIn", snapshotRevision: "99" }),
    ),
  );
  expect(text(view.host)).toContain("signedIn");
  expect(view.host.querySelector('[role="alert"]')).not.toBeNull();
  await act(async () => select(second));
  expect(text(view.host)).toBe("loading");
  expect(view.host.querySelector('[role="alert"]')).toBeNull();
  await act(async () => second.install());
  await act(async () =>
    second.reads[0]?.resolve(snapshot({ snapshotRevision: "0" })),
  );
  expect(text(view.host)).toBe("signedOut");
});

test("卸载之后才完成的监听立即取消，不再启动 RPC 或接受旧回调", async () => {
  const source = new ControlledBridge(snapshot());
  const view = await render(<SnapshotHarness source={source} />);
  await view.unmount();
  await act(async () => source.install());
  expect(source.subscriptions[0]?.stops).toBe(1);
  expect(source.reads).toHaveLength(0);
  await act(async () =>
    source.emit(snapshot({ phase: "signedIn", snapshotRevision: "1" })),
  );
  expect(text(view.host)).toBe("");
});

test("StrictMode 的旧订阅和回调不占用新一轮水位", async () => {
  const source = new ControlledBridge(snapshot());
  const view = await render(
    <StrictMode>
      <SnapshotHarness source={source} />
    </StrictMode>,
  );
  expect(source.subscriptions).toHaveLength(2);
  await act(async () => source.install(0));
  expect(source.subscriptions[0]?.stops).toBe(1);
  expect(source.reads).toHaveLength(0);
  await act(async () =>
    source.emit(snapshot({ phase: "signedIn", snapshotRevision: "999" }), 0),
  );
  await act(async () => source.install(1));
  await act(async () =>
    source.reads[0]?.resolve(snapshot({ snapshotRevision: "1" })),
  );
  expect(text(view.host)).toBe("signedOut");
  await view.unmount();
  expect(source.subscriptions[1]?.stops).toBe(1);
});

test("两个独立消费者都能收到同一来源的相同修订", async () => {
  const source = new ControlledBridge(snapshot());
  const view = await render(
    <>
      <section data-consumer="first">
        <SnapshotHarness source={source} />
      </section>
      <section data-consumer="second">
        <SnapshotHarness source={source} />
      </section>
    </>,
  );
  await act(async () => {
    source.install(0);
    source.install(1);
  });
  await act(async () => {
    source.reads[0]?.resolve(snapshot({ snapshotRevision: "0" }));
    source.reads[1]?.resolve(snapshot({ snapshotRevision: "0" }));
  });
  await act(async () => {
    source.emit(snapshot({ phase: "signedIn", snapshotRevision: "1" }), 0);
    source.emit(snapshot({ phase: "signedIn", snapshotRevision: "1" }), 1);
  });
  for (const consumer of view.host.querySelectorAll<HTMLElement>("section"))
    expect(text(consumer)).toBe("signedIn");
});

test("真实主窗口与发送面板都不会被迟到的旧账户初始快照恢复", async () => {
  for (const window of ["main", "send"]) {
    const source = new ControlledBridge(snapshot());
    const view = await render(
      window === "main" ? (
        <App bridge={source} />
      ) : (
        <SendPanel bridge={source} />
      ),
    );
    await act(async () => source.install());
    await act(async () => source.emit(snapshot({ snapshotRevision: "2" })));
    await act(async () =>
      source.reads[0]?.resolve(
        snapshot({
          phase: "signedIn",
          snapshotRevision: "1",
          draft: {
            id: "old-draft",
            files: [{ name: "旧账户私有文件.pdf", size: 100 }],
          },
        }),
      ),
    );
    expect(text(view.host)).not.toContain("旧账户私有文件.pdf");
    expect(text(view.host)).not.toContain("Example");
    await view.unmount();
  }
});
