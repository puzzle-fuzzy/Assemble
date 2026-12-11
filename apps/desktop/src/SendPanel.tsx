// 发送面板：挑好文件之后，选一台设备发过去。
//
// 它是一个单独的窗口，只认标识：要发的文件、账户里的设备、每一条传输。
// 文件在哪、怎么上传，都在 Rust 那边。挑文件、选设备、发出去，点三下就结束。

import { DisplayPreferencesMenu } from "@assemble/ui/display-preferences";
import {
  Item,
  ItemActions,
  ItemContent,
  ItemDescription,
  ItemMedia,
  ItemTitle,
} from "@assemble/ui/item";
import { ErrorToast, Toaster } from "@assemble/ui/sonner";
import { ArrowRight, Cloud, File, Monitor } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { DesktopSessionGate } from "@/components/desktop-session-gate";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import { Separator } from "@/components/ui/separator";
import { useSnapshot } from "@/hooks/use-snapshot";
import { type Bridge, bridge, toBridgeError } from "@/lib/bridge";
import { canReceiveFiles } from "@/lib/guard";
import { platformName, uiText, useDesktopTranslation } from "@/lib/i18n";
import { messageFor } from "@/lib/messages";
import {
  formatSize,
  transferMetricsSummary,
  transferStatus,
  verdict,
} from "@/lib/transfer-text";
import type { TransferView } from "@/lib/types";
import { UploadControls } from "@/UploadControls";

export interface SendPanelProps {
  /** 默认使用真实的桥接；测试时注入替身。 */
  bridge?: Bridge;
}

/** 全部发完之后，让结果停留这么久再收起面板。 */
const LINGER_MS = 1500;

interface Round {
  source: Bridge;
  scope: string | null;
  draftId: string | null;
  sent: string[] | null;
  problem: string | null;
  pending: boolean;
}

function emptyRound(
  source: Bridge,
  scope: string | null,
  draftId: string | null,
): Round {
  return { source, scope, draftId, sent: null, problem: null, pending: false };
}

export function SendPanel({ bridge: source = bridge }: SendPanelProps) {
  useDesktopTranslation();
  const { snapshot, loadError, retry } = useSnapshot(source);
  // 逐个分支再判断一次"登录了没有"，类型才知道会话里有这台设备自己。
  const signedIn = snapshot?.session.phase === "signedIn";
  const thisDevice =
    signedIn && snapshot.session.phase === "signedIn"
      ? snapshot.session.device.id
      : null;
  const draft = snapshot?.draft ?? null;
  const scope =
    signedIn && snapshot.session.phase === "signedIn"
      ? `${snapshot.session.account.id}:${snapshot.session.device.id}`
      : null;
  const [round, setRound] = useState(() =>
    emptyRound(source, scope, draft?.id ?? null),
  );
  const operation = useRef(0);
  const latest = useRef({ source, scope, draftId: draft?.id ?? null });
  latest.current = { source, scope, draftId: draft?.id ?? null };
  const current =
    round.source === source &&
    round.scope === scope &&
    (draft === null || draft.id === round.draftId);
  // 新草稿先在本次渲染接管界面，不能等 effect 才隐藏旧批次或取消自动收起。
  const visible = current
    ? round
    : emptyRound(source, scope, draft?.id ?? null);
  const { sent, pending, problem } = visible;
  useEffect(() => {
    if (!current) setRound(emptyRound(source, scope, draft?.id ?? null));
  }, [current, source, scope, draft?.id]);
  const others = signedIn
    ? snapshot.devices.filter((device) => device.id !== thisDevice)
    : [];
  // 手机第一期收不了文件：不列成目标，免得选了之后被服务端拒绝。
  const destinations = others.filter((device) =>
    canReceiveFiles(device.platform),
  );
  const hasPhone = others.some((device) => !canReceiveFiles(device.platform));
  const mine = useMemo(
    () =>
      sent
        ? (snapshot?.transfers ?? []).filter((t) => sent.includes(t.id))
        : [],
    [sent, snapshot],
  );
  const outcome = verdict(mine);
  const closing = sent !== null && outcome === "delivered";
  const panelTitle = sent
    ? outcome === "failed"
      ? uiText("someFilesWereNotSent")
      : uiText("sendingEllipsis")
    : uiText("sendFiles");
  useEffect(() => {
    document.title = `${panelTitle} · Assemble`;
  }, [panelTitle]);

  // 全部传完而且没有一个失败：停一会儿让用户看清，然后收起。
  useEffect(() => {
    if (!sent || outcome !== "delivered") return;
    const mine = operation.current;
    const timer = setTimeout(() => {
      const observed = latest.current;
      if (
        mine === operation.current &&
        observed.source === source &&
        observed.scope === scope &&
        observed.draftId === null
      ) {
        void source.closeSendPanel(true);
      }
    }, LINGER_MS);
    return () => clearTimeout(timer);
  }, [outcome, source, scope, sent]);

  function stillCurrent(mine: number, context: Round): boolean {
    const observed = latest.current;
    return (
      mine === operation.current &&
      observed.source === context.source &&
      observed.scope === context.scope &&
      (observed.draftId === null || observed.draftId === context.draftId)
    );
  }

  // 云盘不是一个设备：在面板里它排在设备名单的最前面，永远可以选。
  async function sendTo(destination: string | "drive") {
    if (
      !draft ||
      !scope ||
      latest.current.source !== source ||
      latest.current.scope !== scope ||
      latest.current.draftId !== draft.id
    )
      return;
    const mine = ++operation.current;
    const context = emptyRound(source, scope, draft.id);
    setRound({ ...context, pending: true });
    try {
      const ids =
        destination === "drive"
          ? await source.sendToDrive(draft.id)
          : await source.sendToDevice(destination, draft.id);
      if (stillCurrent(mine, context)) setRound({ ...context, sent: ids });
    } catch (error: unknown) {
      if (stillCurrent(mine, context)) {
        setRound({ ...context, problem: toBridgeError(error).code });
      }
    }
  }

  async function retryFailed() {
    const attempt = ++operation.current;
    const context = visible;
    setRound({ ...context, pending: true, problem: null });
    try {
      for (const transfer of mine) {
        if (!stillCurrent(attempt, context)) return;
        if (transfer.phase === "failed" && transfer.retryable) {
          await source.retryTransfer(transfer.id);
        }
      }
      if (stillCurrent(attempt, context))
        setRound({ ...context, pending: false, problem: null });
    } catch (error: unknown) {
      if (stillCurrent(attempt, context)) {
        setRound({
          ...context,
          pending: false,
          problem: toBridgeError(error).code,
        });
      }
    }
  }

  async function close() {
    try {
      await source.closeSendPanel();
    } catch (error: unknown) {
      // 面板关不掉不影响文件：主窗口里还看得到这几条传输。
      console.warn(messageFor(toBridgeError(error)));
    }
  }

  if (!signedIn)
    return (
      <DesktopSessionGate
        source={source}
        snapshot={snapshot}
        loadError={loadError}
        onRetry={retry}
        onClose={() => source.closeSendPanel()}
      />
    );

  return (
    <main className="flex min-h-screen w-full flex-col gap-4 bg-background px-5 py-5 text-foreground">
      <Toaster closeButton containerAriaLabel={uiText("actionNotifications")} />
      <header className="flex items-center justify-between gap-3">
        <h1 className="text-base leading-none font-semibold">{panelTitle}</h1>
        <DisplayPreferencesMenu />
      </header>
      <ErrorToast message={loadError} />
      <ErrorToast
        message={problem ? messageFor(toBridgeError({ code: problem })) : null}
      />
      {!snapshot ? (
        <p className="text-sm text-muted-foreground">
          {uiText("openingEllipsis")}
        </p>
      ) : null}

      {snapshot && signedIn && !draft && !sent ? (
        <>
          <p className="text-sm text-muted-foreground">
            {uiText("noFilesSelected")}
          </p>
          <div className="flex flex-wrap gap-2">
            <Button
              onClick={() => void source.startSend().catch(() => undefined)}
            >
              {uiText("chooseAgain")}
            </Button>
            <Button variant="outline" onClick={() => void close()}>
              {uiText("close")}
            </Button>
          </div>
        </>
      ) : null}

      {draft && !sent ? (
        <>
          <ul
            className="flex flex-col gap-3"
            aria-label={uiText("selectedFiles")}
          >
            {draft.files.map((file, index) => (
              <Item
                asChild
                size="sm"
                className="px-0"
                key={`${draft.id}:${
                  // biome-ignore lint/suspicious/noArrayIndexKey: 每个草稿版本的顺序固定，同名同大小的文件仍可各自显示。
                  index
                }`}
              >
                <li>
                  <ItemMedia variant="icon">
                    <File aria-hidden />
                  </ItemMedia>
                  <ItemContent className="min-w-0">
                    <ItemTitle className="line-clamp-none wrap-anywhere">
                      {file.name}
                    </ItemTitle>
                    <ItemDescription>{formatSize(file.size)}</ItemDescription>
                  </ItemContent>
                </li>
              </Item>
            ))}
          </ul>
          <Separator />
          <ul
            className="flex flex-col gap-2"
            aria-label={uiText("chooseADestination")}
          >
            <li>
              <Item variant="outline" asChild>
                <button
                  type="button"
                  className="text-left enabled:hover:bg-accent/50 disabled:pointer-events-none disabled:opacity-50"
                  disabled={pending}
                  onClick={() => void sendTo("drive")}
                >
                  <ItemMedia variant="icon">
                    <Cloud aria-hidden />
                  </ItemMedia>
                  <ItemContent className="min-w-0">
                    <ItemTitle className="line-clamp-none wrap-anywhere">
                      {uiText("uploadToCloudDrive")}
                    </ItemTitle>
                  </ItemContent>
                  <ItemActions>
                    <ArrowRight aria-hidden className="size-4" />
                  </ItemActions>
                </button>
              </Item>
            </li>
            {destinations.map((device) => (
              <li key={device.id}>
                <Item variant="outline" asChild>
                  <button
                    type="button"
                    className="text-left enabled:hover:bg-accent/50 disabled:pointer-events-none disabled:opacity-50"
                    disabled={!device.online || pending}
                    onClick={() => void sendTo(device.id)}
                  >
                    <ItemMedia variant="icon">
                      <Monitor aria-hidden />
                    </ItemMedia>
                    <ItemContent className="min-w-0">
                      <ItemTitle className="line-clamp-none wrap-anywhere">
                        {uiText("sendToDeviceName", { name: device.name })}
                      </ItemTitle>
                      <ItemDescription>
                        {platformName(device.platform)} ·{" "}
                        {device.online ? uiText("online") : uiText("offline")}
                      </ItemDescription>
                    </ItemContent>
                    <ItemActions>
                      <ArrowRight aria-hidden className="size-4" />
                    </ItemActions>
                  </button>
                </Item>
              </li>
            ))}
          </ul>
          {hasPhone ? (
            <p className="text-xs text-muted-foreground">
              {uiText("phoneCannotReceiveYet")}
            </p>
          ) : null}
        </>
      ) : null}

      {sent ? (
        <>
          <ul className="flex flex-col gap-2">
            {mine.map((transfer) => (
              <SentFile
                key={transfer.id}
                transfer={transfer}
                source={source}
                onError={(code) =>
                  setRound((current) =>
                    current === visible
                      ? { ...current, problem: code }
                      : current,
                  )
                }
              />
            ))}
          </ul>
          {outcome === "failed" ? (
            <>
              {mine.some((t) => t.phase === "failed" && t.retryable) ? (
                <Button
                  variant="outline"
                  disabled={pending}
                  onClick={() => void retryFailed()}
                >
                  {uiText("retryUnsentFiles")}
                </Button>
              ) : null}
              <Button
                variant="outline"
                disabled={pending}
                onClick={() => void close()}
              >
                {uiText("close")}
              </Button>
            </>
          ) : (
            <p className="text-sm text-muted-foreground">
              {closing
                ? uiText("sent")
                : uiText("thisWindowClosesWhenTheTransferFinishes")}
            </p>
          )}
        </>
      ) : null}
    </main>
  );
}

function SentFile({
  transfer,
  source,
  onError,
}: {
  transfer: TransferView;
  source: Bridge;
  onError: (code: string | null) => void;
}) {
  const metrics = transferMetricsSummary(transfer);
  return (
    <Item variant="outline" size="xs" asChild>
      <li>
        <ItemContent className="min-w-0">
          <ItemTitle
            className="block max-w-full truncate"
            title={transfer.name}
          >
            {transfer.name}
          </ItemTitle>
          {["inProgress", "paused", "queued"].includes(transfer.phase) ? (
            <Progress
              aria-label={uiText("transferProgressFor", {
                value0: transfer.name,
              })}
              className="mt-2"
              value={transfer.progress * 100}
            />
          ) : null}
          <p
            className={
              transfer.phase === "failed"
                ? "mt-1 text-xs text-destructive"
                : "mt-1 text-xs text-muted-foreground"
            }
          >
            {transferStatus(transfer)}
          </p>
          {metrics ? (
            <p className="mt-1 text-xs text-muted-foreground tabular-nums">
              {metrics}
            </p>
          ) : null}
        </ItemContent>
        <UploadControls
          source={source}
          transfer={transfer}
          onError={onError}
          withCancel
        />
      </li>
    </Item>
  );
}
