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
import { ErrorToast, Toaster } from "@assemble/ui/sonner";
import { Spinner } from "@assemble/ui/spinner";
import { useRef, useState } from "react";
import { type Bridge, toBridgeError } from "@/lib/bridge";
import { uiText, useDesktopTranslation } from "@/lib/i18n";
import { messageFor } from "@/lib/messages";
import { noticeText } from "@/lib/notice-text";
import type { Snapshot } from "@/lib/types";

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
  onClose,
}: {
  source: Bridge;
  snapshot: Snapshot | null;
  loadError: string | null;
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
      <ErrorToast
        message={
          loadError ??
          (visible.error
            ? messageFor(toBridgeError({ code: visible.error }))
            : null) ??
          (snapshot?.notice ? noticeText(snapshot.notice) : null)
        }
        onDismiss={
          snapshot?.notice && !loadError && !visible.error
            ? () => void perform("dismissNotice")
            : undefined
        }
      />
      <Dialog open>
        <DialogContent
          className="gap-4 bg-transparent p-6 text-center shadow-none ring-0 sm:max-w-sm motion-reduce:animate-none"
          showCloseButton={false}
          onEscapeKeyDown={(event) => event.preventDefault()}
          onInteractOutside={(event) => event.preventDefault()}
        >
          <EmptyMedia
            variant="icon"
            className="mx-auto mb-0 size-10 rounded-2xl bg-neutral-950 text-white"
          >
            {!snapshot || signingIn || visible.pending === "signIn" ? (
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
            <DialogDescription className="text-center leading-6">
              {uiText(
                !snapshot
                  ? "loadingDeviceStatusEllipsis"
                  : signingIn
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
          <div className="flex flex-wrap items-center justify-center gap-2">
            {onClose && !signingIn && (
              <Button
                variant="outline"
                className="rounded-full"
                disabled={visible.pending === "close"}
                onClick={() => void perform("close")}
              >
                {uiText("close")}
              </Button>
            )}
            {signingIn ? (
              <Button
                variant="outline"
                className="rounded-full"
                disabled={visible.pending === "cancelSignIn"}
                onClick={() => void perform("cancelSignIn")}
              >
                {uiText("cancelSignIn")}
              </Button>
            ) : (
              <Button
                variant="outline"
                className="rounded-full"
                disabled={!snapshot || unavailable || visible.pending !== null}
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
        </DialogContent>
      </Dialog>
    </>
  );
}
