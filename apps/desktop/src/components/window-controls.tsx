import { Button } from "@assemble/ui/button";
import { Copy, Minus, Square, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import type { Bridge, UnlistenFn } from "@/lib/bridge";
import { uiText } from "@/lib/i18n";

type WindowSource = Pick<
  Bridge,
  | "mainWindowIsMaximized"
  | "mainWindowMinimize"
  | "mainWindowToggleMaximize"
  | "mainWindowClose"
  | "subscribeMainWindowMaximized"
>;

/** 仅 Windows 主窗口显示；所有操作仍由 Rust 核验调用窗口。 */
export function WindowControls({ source }: { source: WindowSource }) {
  const [maximized, setMaximized] = useState(false);
  const [pending, setPending] = useState(false);
  const busy = useRef(false);

  useEffect(() => {
    let active = true;
    let changed = false;
    let stop: UnlistenFn | undefined;
    // 先监听系统缩放，避免迟到的初始查询盖回双击或快捷键产生的新状态。
    void source
      .subscribeMainWindowMaximized((value) => {
        changed = true;
        if (active) setMaximized(value);
      })
      .then(async (unlisten) => {
        if (!active) {
          unlisten();
          return;
        }
        stop = unlisten;
        const value = await source.mainWindowIsMaximized();
        if (active && !changed) setMaximized(value);
      })
      .catch(() => {});
    return () => {
      active = false;
      stop?.();
    };
  }, [source]);

  async function perform(action: () => Promise<void>) {
    if (busy.current) return;
    busy.current = true;
    setPending(true);
    try {
      await action();
    } catch {
      toast.error(uiText("windowControlFailed"));
    } finally {
      busy.current = false;
      setPending(false);
    }
  }

  const maximizeLabel = uiText(maximized ? "windowRestore" : "windowMaximize");
  return (
    <>
      <Button
        type="button"
        size="icon"
        variant="ghost"
        aria-label={uiText("windowMinimize")}
        title={uiText("windowMinimize")}
        disabled={pending}
        onClick={() => void perform(() => source.mainWindowMinimize())}
      >
        <Minus aria-hidden="true" />
      </Button>
      <Button
        type="button"
        size="icon"
        variant="ghost"
        aria-label={maximizeLabel}
        title={maximizeLabel}
        disabled={pending}
        onClick={() => void perform(() => source.mainWindowToggleMaximize())}
      >
        {maximized ? (
          <Copy aria-hidden="true" />
        ) : (
          <Square aria-hidden="true" />
        )}
      </Button>
      <Button
        type="button"
        size="icon"
        variant="ghost"
        className="hover:bg-destructive hover:text-white dark:hover:bg-destructive"
        aria-label={uiText("windowClose")}
        title={uiText("windowClose")}
        disabled={pending}
        onClick={() => void perform(() => source.mainWindowClose())}
      >
        <X aria-hidden="true" />
      </Button>
    </>
  );
}
