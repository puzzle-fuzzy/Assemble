import { ICON_VARIANTS } from "@assemble/display/brand";
import { Button } from "@assemble/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@assemble/ui/dialog";
import { EmptyMedia } from "@assemble/ui/empty";
import { Toaster } from "@assemble/ui/sonner";
import { Spinner } from "@assemble/ui/spinner";
import { X } from "lucide-react";
import { useRef, useState } from "react";
import { type Bridge, toBridgeError } from "@/lib/bridge";
import { uiText, useDesktopTranslation } from "@/lib/i18n";
import { messageFor } from "@/lib/messages";
import { noticeText } from "@/lib/notice-text";
import type { Snapshot } from "@/lib/types";
import { WindowControls } from "./window-controls";

type Action = "signIn" | "cancelSignIn" | "dismissNotice" | "close";

interface ActionState {
  source: Bridge;
  pending: Action | null;
  error: string | null;
}

/** 会话确认之前不挂载业务界面，避免只用遮罩挡住已经启动的页面。 */
export function DesktopSessionGate({
  source,
  snapshot,
  loadError,
  windowsTitlebar = false,
  onCancel,
  onRetry,
  onClose,
}: {
  source: Bridge;
  snapshot: Snapshot | null;
  loadError: string | null;
  windowsTitlebar?: boolean;
  onCancel?: () => void;
  onRetry?: () => void;
  onClose?: () => Promise<void>;
}) {
  useDesktopTranslation();
  const latest = useRef({ source, snapshot });
  latest.current = { source, snapshot };
  const request = useRef({
    source,
    revision: 0,
    action: null as Action | null,
  });
  const [state, setState] = useState<ActionState>({
    source,
    pending: null,
    error: null,
  });
  const visible =
    state.source === source ? state : { pending: null, error: null };
  const signingIn = snapshot?.session.phase === "signingIn";
  const unavailable = snapshot?.service.reachable === false;
  const failed = !snapshot && Boolean(loadError);
  const cancelButton = useRef<HTMLButtonElement>(null);
  const problem =
    loadError ??
    (visible.error
      ? messageFor(toBridgeError({ code: visible.error }))
      : null) ??
    (snapshot?.notice ? noticeText(snapshot.notice) : null);

  async function perform(action: Action) {
    if (request.current.source === source && request.current.action === action)
      return;
    const revision = request.current.revision + 1;
    request.current = { source, revision, action };
    setState({ source, pending: action, error: null });
    const current = () =>
      latest.current.source === source && request.current.revision === revision;
    try {
      if (action === "close") await onClose?.();
      else if (
        action === "cancelSignIn" &&
        !latest.current.snapshot &&
        onCancel
      )
        onCancel();
      else await source[action]();
    } catch (error: unknown) {
      if (current()) {
        const failure = toBridgeError(error);
        // Rust 已给出具体的超时／取消原因时，只显示这一份通知。
        if (
          failure.code !== "LOGIN_CALLBACK_FAILED" ||
          !latest.current.snapshot?.notice
        ) {
          setState({ source, pending: action, error: failure.code });
        }
      }
    } finally {
      if (current()) {
        request.current.action = null;
        setState((previous) => ({ ...previous, pending: null }));
      }
    }
  }

  if (snapshot?.session.phase === "signedIn") return null;

  return (
    <>
      <main className="h-dvh bg-background" aria-label="Assemble" />
      <Toaster closeButton containerAriaLabel={uiText("actionNotifications")} />
      <Dialog open>
        <DialogContent
          className={
            windowsTitlebar
              ? "top-0 left-0 grid h-dvh w-full max-w-none translate-x-0 translate-y-0 grid-rows-[3rem_1fr] gap-0 rounded-none bg-background p-0 text-center shadow-none ring-0 sm:max-w-none data-open:animate-none data-closed:animate-none"
              : "gap-4 bg-transparent p-6 text-center shadow-none ring-0 sm:max-w-sm motion-reduce:animate-none"
          }
          showCloseButton={false}
          onOpenAutoFocus={
            windowsTitlebar
              ? (event) => {
                  event.preventDefault();
                  cancelButton.current?.focus();
                }
              : undefined
          }
          onEscapeKeyDown={(event) => event.preventDefault()}
          onInteractOutside={(event) => event.preventDefault()}
        >
          {windowsTitlebar && (
            <fieldset
              className="flex h-12 min-w-0 items-center border-0 px-2"
              aria-label={uiText("windowControls")}
            >
              <div data-tauri-drag-region className="h-full flex-1" />
              <WindowControls source={source} />
            </fieldset>
          )}
          <div
            className={
              windowsTitlebar
                ? "flex min-h-0 flex-col items-center justify-center gap-4 px-6 pb-12"
                : "contents"
            }
          >
            <EmptyMedia
              variant="icon"
              className="mx-auto mb-0 size-10 rounded-2xl bg-neutral-950 text-white"
            >
              {(!snapshot && !failed) ||
              signingIn ||
              visible.pending === "signIn" ? (
                <Spinner
                  className="motion-reduce:animate-none"
                  aria-label={uiText(
                    snapshot ? "signingIn" : "loadingDeviceStatusEllipsis",
                  )}
                />
              ) : (
                <img
                  src={`${import.meta.env.BASE_URL ?? "/"}${ICON_VARIANTS[import.meta.env.DEV ? "development" : "production"].filename}`}
                  width={32}
                  height={32}
                  className="size-8"
                  alt=""
                  aria-hidden="true"
                />
              )}
            </EmptyMedia>
            <DialogHeader className="items-center text-center">
              <DialogTitle className="text-lg font-semibold leading-6">
                {!snapshot
                  ? "Assemble"
                  : uiText(
                      signingIn || visible.pending === "signIn"
                        ? "signingIn"
                        : "loginRequired",
                    )}
              </DialogTitle>
              <DialogDescription
                className="text-center leading-6"
                role={!snapshot && problem ? "alert" : undefined}
              >
                {!snapshot
                  ? (problem ?? uiText("loadingDeviceStatusEllipsis"))
                  : uiText(
                      signingIn
                        ? "browserSignInPending"
                        : unavailable
                          ? "theServerIsUnavailableSignInWhenTheConnectionIsRestored"
                          : "loginRequiredDescription",
                    )}
                {!unavailable && snapshot && (
                  <span className="block">
                    {uiText(
                      signingIn
                        ? "browserSignInAutoEnter"
                        : "loginRequiredBrowser",
                    )}
                  </span>
                )}
              </DialogDescription>
            </DialogHeader>
            {snapshot && problem && (
              <div
                role="alert"
                className="flex max-w-sm items-center gap-1 text-sm text-destructive"
              >
                <span>{problem}</span>
                {snapshot.notice && !loadError && !visible.error && (
                  <Button
                    variant="ghost"
                    size="icon"
                    className="size-6 shrink-0"
                    data-close-button
                    aria-label={uiText("dismiss")}
                    onClick={() => void perform("dismissNotice")}
                  >
                    <X className="size-3" aria-hidden="true" />
                  </Button>
                )}
              </div>
            )}
            <div className="flex flex-wrap items-center justify-center gap-2">
              {(windowsTitlebar || onClose) && !signingIn && (
                <Button
                  ref={cancelButton}
                  variant="outline"
                  className="rounded-full"
                  disabled={
                    visible.pending === (onClose ? "close" : "cancelSignIn")
                  }
                  onClick={() =>
                    void perform(onClose ? "close" : "cancelSignIn")
                  }
                >
                  {uiText(windowsTitlebar ? "cancel" : "close")}
                </Button>
              )}
              {signingIn ? (
                <Button
                  variant="outline"
                  className="rounded-full"
                  disabled={visible.pending === "cancelSignIn"}
                  onClick={() => void perform("cancelSignIn")}
                >
                  {uiText(windowsTitlebar ? "cancel" : "cancelSignIn")}
                </Button>
              ) : failed && onRetry ? (
                <Button
                  variant="outline"
                  className="rounded-full"
                  onClick={onRetry}
                >
                  {uiText("retryDeviceStatus")}
                </Button>
              ) : (
                <Button
                  variant="outline"
                  className="rounded-full"
                  disabled={
                    !snapshot || unavailable || visible.pending !== null
                  }
                  onClick={() => void perform("signIn")}
                >
                  {uiText(
                    visible.pending === "signIn"
                      ? "signingIn"
                      : "signInWithBrowser",
                  )}
                </Button>
              )}
            </div>
          </div>
        </DialogContent>
      </Dialog>
    </>
  );
}
