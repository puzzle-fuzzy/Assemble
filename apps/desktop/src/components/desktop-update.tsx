import { Button } from "@assemble/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "@assemble/ui/popover";
import { CircleAlert, Download, RefreshCw } from "lucide-react";
import { useRef, useState } from "react";
import { type Bridge, toBridgeError } from "@/lib/bridge";
import { formatBuildInfo } from "@/lib/build-info";
import { uiText } from "@/lib/i18n";
import type { UpdateView } from "@/lib/types";
import { updateStatus } from "@/lib/update-text";

/** 顶部始终保留版本入口，只在有新版或更新失败时增加图标。 */
export function DesktopUpdate({
  source,
  update,
  open,
  onOpenChange,
  onError,
}: {
  source: Pick<Bridge, "updateCheck" | "updateRestart">;
  update?: UpdateView;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onError: (code: string | null) => void;
}) {
  const [busy, setBusy] = useState(false);
  const pending = useRef(false);
  const version = formatBuildInfo(__ASSEMBLE_BUILD__);
  const ready = update?.state === "ready";
  const downloading = update?.state === "downloading";
  const failed = update?.state === "failed";
  const status = update ? updateStatus(update) : "";

  // 更新状态只接受 Rust 推送，避免把命令返回当作安装成功。
  async function run(action: () => Promise<unknown>) {
    if (pending.current) return;
    pending.current = true;
    setBusy(true);
    onError(null);
    try {
      await action();
    } catch (error) {
      onError(toBridgeError(error).code);
    } finally {
      pending.current = false;
      setBusy(false);
    }
  }

  return (
    <div className="flex min-w-0 items-center gap-1">
      <Popover open={open} onOpenChange={onOpenChange}>
        <PopoverTrigger asChild>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            className="min-w-0 text-xs text-muted-foreground"
            title={`${version} · ${uiText("softwareUpdates")}`}
          >
            <span className="max-w-24 truncate sm:max-w-56">{version}</span>
            <span className="sr-only">{uiText("softwareUpdates")}</span>
          </Button>
        </PopoverTrigger>
        <PopoverContent
          id="desktop-update-panel"
          align="end"
          aria-label={uiText("softwareUpdates")}
          className="max-w-[calc(100vw-2rem)] motion-reduce:animate-none"
        >
          <p className="break-words select-text font-medium">{version}</p>
          {update && (
            <>
              <p data-testid="update-status">{status}</p>
              {update.state !== "unsupported" && (
                <Button
                  type="button"
                  size="sm"
                  variant={ready ? "default" : "outline"}
                  disabled={busy || update.state === "checking" || downloading}
                  onClick={() =>
                    void run(() =>
                      ready ? source.updateRestart() : source.updateCheck(),
                    )
                  }
                >
                  {uiText(ready ? "updateRestart" : "updateCheck")}
                </Button>
              )}
            </>
          )}
        </PopoverContent>
      </Popover>
      {(ready || downloading || failed) && (
        <Button
          type="button"
          size="icon"
          variant="ghost"
          className={failed ? "text-destructive" : "text-primary"}
          aria-label={ready ? uiText("updateRestart") : status}
          title={ready ? `${uiText("updateRestart")} · ${status}` : status}
          disabled={busy}
          onClick={() => {
            if (ready) void run(() => source.updateRestart());
            else onOpenChange(true);
          }}
        >
          {ready ? (
            <RefreshCw aria-hidden="true" />
          ) : failed ? (
            <CircleAlert aria-hidden="true" />
          ) : (
            <Download aria-hidden="true" />
          )}
        </Button>
      )}
    </div>
  );
}
