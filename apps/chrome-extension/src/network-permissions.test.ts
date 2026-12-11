import { expect, test } from "bun:test";
import {
  type NetworkPermissionsApi,
  observeNetworkPermissions,
} from "./network-permissions";

function fixture() {
  let allowed = false;
  let apiAllowed = false;
  const added: (() => void)[] = [];
  const removed: (() => void)[] = [];
  const listeners = new Set<unknown>();
  let registrations = 0;
  const api = {
    permissions: {
      contains: async (request: {
        permissions?: string[];
        origins?: string[];
      }) =>
        (!request.permissions || apiAllowed) && (!request.origins || allowed),
      remove: async () => {
        apiAllowed = false;
        for (const notify of removed) notify();
        return true;
      },
      onAdded: { addListener: (listener: () => void) => added.push(listener) },
      onRemoved: {
        addListener: (listener: () => void) => removed.push(listener),
      },
    },
    get webRequest() {
      if (!apiAllowed) return undefined;
      return {
        onHeadersReceived: {
          hasListener: (listener: unknown) => listeners.has(listener),
          addListener: (listener: unknown) => {
            if (!allowed) throw new Error("HOST_PERMISSIONS_REQUIRED");
            registrations++;
            listeners.add(listener);
          },
          removeListener: (listener: unknown) => listeners.delete(listener),
        },
      };
    },
  };
  return {
    api: api as unknown as NetworkPermissionsApi,
    setAllowed(value: boolean) {
      allowed = value;
      if (value) apiAllowed = true;
      for (const notify of value ? added : removed) notify();
    },
    listeners,
    registrations: () => registrations,
  };
}

test("未授予网站权限时不注册网络监听，授权后只注册一次，撤权立即停止", async () => {
  const f = fixture();
  const refresh = observeNetworkPermissions(f.api, () => {});
  expect(await refresh()).toBe(false);
  expect(f.registrations()).toBe(0);
  f.setAllowed(true);
  expect(await refresh()).toBe(true);
  expect(await refresh()).toBe(true);
  expect(f.registrations()).toBe(1);
  f.setAllowed(false);
  expect(f.listeners.size).toBe(0);
  expect(await refresh()).toBe(false);
});

test("worker 重启后重新核验授权，保留授权时恢复监听，撤权后不恢复", async () => {
  const f = fixture();
  f.setAllowed(true);
  const restored = observeNetworkPermissions(f.api, () => {});
  expect(f.listeners.size).toBe(1);
  expect(await restored()).toBe(true);
  expect(f.listeners.size).toBe(1);
  f.listeners.clear();
  const restarted = observeNetworkPermissions(f.api, () => {});
  expect(await restarted()).toBe(true);
  expect(f.listeners.size).toBe(1);
  f.setAllowed(false);
  expect(f.listeners.size).toBe(0);
  expect(await restarted()).toBe(false);
  expect(await observeNetworkPermissions(f.api, () => {})()).toBe(false);
});

test("撤权后的旧允许回执不会重新开启监听", async () => {
  const f = fixture();
  let resolve!: (value: boolean) => void;
  f.api.permissions.contains = () =>
    new Promise<boolean>((done) => {
      resolve = done;
    });
  const refresh = observeNetworkPermissions(f.api, () => {});
  const old = resolve;
  f.api.permissions.contains = async () => false;
  f.setAllowed(false);
  old(true);
  expect(await refresh()).toBe(false);
  expect(f.registrations()).toBe(0);
});
