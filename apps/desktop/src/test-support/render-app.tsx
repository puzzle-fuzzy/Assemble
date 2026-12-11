// 按真实菜单进入对应页面；旧测试的“账户”简称指向账户中心。

import { act } from "react";
import { App } from "@/App";
import type { Bridge } from "@/lib/bridge";
import { button, click, render, settle } from "@/test-support/dom";

export async function renderApp(source: Bridge, section?: string) {
  const view = await render(<App bridge={source} />);
  await settle();
  // 登录拦截期间没有业务导航，测试应直接操作弹窗。
  if (!view.host.querySelector('[data-slot="sidebar"]')) return view;
  if (section === "账户" || section === "账户中心")
    await navigateAccount(view.host);
  else if (section === "设置") await navigateSettings(view.host);
  else if (section === "消息" || section === "传输任务") {
    await click(
      button(view.host, "消息，有未读消息") ?? button(view.host, "消息"),
    );
    if (section === "传输任务") {
      const tasks = [
        ...view.host.querySelectorAll<HTMLButtonElement>(
          "#view-messages button",
        ),
      ].find((item) => item.textContent?.startsWith("传输任务（"));
      await click(tasks);
    }
  } else if (section) await click(button(view.host, section));
  return view;
}

export async function openAccountMenu(host: HTMLElement) {
  const trigger = button(host, "账户菜单");
  if (!trigger) throw new Error("缺少侧栏账户菜单");
  await act(async () => {
    trigger.focus();
    trigger.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
    );
  });
  await settle();
  return trigger;
}

async function selectAccountAction(host: HTMLElement, label: string) {
  await openAccountMenu(host);
  const item = [
    ...document.body.querySelectorAll<HTMLElement>('[role="menuitem"]'),
  ].find((candidate) => candidate.textContent === label);
  await click(item);
}

export function navigateAccount(host: HTMLElement) {
  return selectAccountAction(host, "账户中心");
}

export function navigateSettings(host: HTMLElement) {
  return selectAccountAction(host, "设置");
}
