import { Alert, AlertDescription } from "@assemble/ui/alert";
import { Badge } from "@assemble/ui/badge";
import { Button } from "@assemble/ui/button";
import { DisplayPreferencesMenu } from "@assemble/ui/display-preferences";
import { Input } from "@assemble/ui/input";
import { Progress } from "@assemble/ui/progress";
import {
  ArrowDownToLine,
  ArrowLeftRight,
  Check,
  Copy,
  FileIcon,
  LoaderCircle,
  Upload,
  X,
} from "lucide-react";
import { QRCodeSVG } from "qrcode.react";
import { type DragEvent, useEffect, useRef, useState } from "react";
import { codeFor } from "./lib/api";
import { parseInvitation } from "./lib/crypto";
import { useQuickTranslation } from "./lib/i18n";
import { safeName } from "./lib/protocol";
import { initialView, QuickTransfer, type View } from "./lib/transfer";

function size(bytes: number, language: string): string {
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  const unit = Math.min(
    4,
    Math.max(0, Math.floor(Math.log2(Math.max(1, bytes)) / 10)),
  );
  return `${new Intl.NumberFormat(language, { maximumFractionDigits: unit ? 1 : 0 }).format(bytes / 1024 ** unit)} ${units[unit]}`;
}

export function App() {
  const { t, i18n } = useQuickTranslation();
  const [view, setView] = useState<View>(initialView);
  const current = useRef(view);
  current.current = view;
  const engine = useRef<QuickTransfer | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const [link, setLink] = useState("");
  const [copied, setCopied] = useState(false);
  const [showLink, setShowLink] = useState(false);
  const [dragging, setDragging] = useState(false);
  const copiedTimer = useRef<ReturnType<typeof setTimeout> | undefined>(
    undefined,
  );
  const supported =
    typeof crypto !== "undefined" && !!crypto.subtle && isSecureContext;

  useEffect(() => {
    const controller = new QuickTransfer(setView);
    engine.current = controller;
    if (location.hash) {
      try {
        const invite = parseInvitation(location.hash);
        // 密钥只用于当前页面，不让接收链接留在地址栏和后续页面的历史条目中。
        history.replaceState(null, "", location.pathname + location.search);
        if (!supported) controller.fail("QUICK_UNSUPPORTED");
        else if (invite) void controller.join(invite.room, invite.secret);
        else controller.fail("QUICK_INVALID");
      } catch {
        controller.fail("QUICK_INVALID");
      }
    }
    const beforeUnload = (event: BeforeUnloadEvent) => {
      if (["sending", "receiving"].includes(current.current.phase)) {
        event.preventDefault();
        event.returnValue = "";
      }
    };
    const pageHide = () => engine.current?.close();
    const pageShow = (event: PageTransitionEvent) => {
      if (event.persisted) {
        engine.current = new QuickTransfer(setView);
        setView(initialView());
      }
    };
    window.addEventListener("beforeunload", beforeUnload);
    window.addEventListener("pagehide", pageHide);
    window.addEventListener("pageshow", pageShow);
    return () => {
      clearTimeout(copiedTimer.current);
      window.removeEventListener("beforeunload", beforeUnload);
      window.removeEventListener("pagehide", pageHide);
      window.removeEventListener("pageshow", pageShow);
      engine.current?.close();
    };
  }, [supported]);

  useEffect(() => {
    document.title = `${t(view.role === "receiver" ? "receiveTitle" : "title")} · Assemble`;
  }, [view.role, t]);

  function reset() {
    engine.current?.close();
    engine.current = new QuickTransfer(setView);
    setView(initialView());
    setShowLink(false);
    setCopied(false);
    setLink("");
  }
  async function select(file: File | undefined) {
    if (!file || !supported) return;
    setShowLink(false);
    try {
      await engine.current?.select(file);
    } catch (error) {
      engine.current?.fail(codeFor(error));
    }
  }
  function drop(event: DragEvent<HTMLElement>) {
    event.preventDefault();
    setDragging(false);
    if (view.phase === "welcome") void select(event.dataTransfer.files[0]);
  }
  function join() {
    try {
      const url = new URL(link.trim());
      const invitation = parseInvitation(url.hash);
      if (
        url.origin !== location.origin ||
        url.pathname !== "/quick/" ||
        !invitation
      )
        throw new Error("QUICK_INVALID");
      void engine.current?.join(invitation.room, invitation.secret);
    } catch {
      engine.current?.fail("QUICK_INVALID");
    }
  }
  async function copy() {
    if (!view.invite) return;
    try {
      await navigator.clipboard.writeText(view.invite);
      setCopied(true);
      clearTimeout(copiedTimer.current);
      copiedTimer.current = setTimeout(() => setCopied(false), 1600);
    } catch {
      setShowLink(true);
    }
  }

  const active = ["sending", "receiving"].includes(view.phase);
  const progress = view.file?.size
    ? Math.min(100, (view.bytes / view.file.size) * 100)
    : view.phase === "complete"
      ? 100
      : 0;
  const canSelect =
    view.role === "sender" &&
    ["complete", "cancelled", "declined"].includes(view.phase);
  const error = supported ? view.error : "QUICK_UNSUPPORTED";

  return (
    <div className="quick-shell">
      <header className="quick-header">
        <a
          className="inline-flex items-center gap-2 font-semibold tracking-tight"
          href="/quick/"
        >
          <ArrowLeftRight className="size-5 text-primary" aria-hidden="true" />{" "}
          Assemble
        </a>
        <DisplayPreferencesMenu />
      </header>
      <main className="quick-workspace">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h1 className="quick-heading">
            {t(view.role === "receiver" ? "receiveTitle" : "title")}
          </h1>
          {view.mode !== "connecting" && (
            <Badge variant="secondary" data-testid="transport-mode">
              {t(view.mode)}
            </Badge>
          )}
        </div>
        {error && (
          <Alert variant="destructive">
            <AlertDescription>
              {t(`errors.${error}`, {
                defaultValue: t("errors.QUICK_CONNECTION"),
              })}
            </AlertDescription>
          </Alert>
        )}

        {view.phase === "welcome" ? (
          <>
            <section
              className="quick-drop"
              data-dragging={dragging}
              aria-label={t("selectFile")}
              onDragOver={(event) => {
                event.preventDefault();
                setDragging(true);
              }}
              onDragLeave={() => setDragging(false)}
              onDrop={drop}
            >
              <Upload
                className="size-8 text-muted-foreground"
                aria-hidden="true"
              />
              <p className="text-sm text-muted-foreground">{t("dropFile")}</p>
              <Button
                size="lg"
                onClick={() => input.current?.click()}
                disabled={!supported}
              >
                {t("selectFile")}
              </Button>
            </section>
            <form
              className="flex gap-2"
              onSubmit={(event) => {
                event.preventDefault();
                join();
              }}
            >
              <Input
                type="url"
                value={link}
                onChange={(event) => setLink(event.target.value)}
                aria-label={t("invite")}
                placeholder={t("pasteInvite")}
                autoComplete="off"
                spellCheck={false}
                disabled={!supported}
              />
              <Button
                type="submit"
                variant="outline"
                disabled={!supported || !link.trim()}
              >
                {t("join")}
              </Button>
            </form>
          </>
        ) : (
          <>
            {view.file && (
              <div className="quick-file">
                <div className="quick-file-icon">
                  <FileIcon aria-hidden="true" />
                </div>
                <div className="min-w-0 flex-1">
                  <h2 className="break-words text-base font-medium">
                    {view.file.name}
                  </h2>
                  <p className="mt-1 text-sm tabular-nums text-muted-foreground">
                    {size(view.file.size, i18n.language)}
                  </p>
                </div>
                {view.phase === "complete" && (
                  <Check className="size-5 text-primary" aria-hidden="true" />
                )}
              </div>
            )}

            {!(view.role === "receiver" && view.phase === "offered") && (
              <div
                role="status"
                className="flex min-h-6 items-center gap-2 text-sm text-muted-foreground"
                data-testid="transfer-status"
              >
                {["creating", "connecting"].includes(view.phase) && (
                  <LoaderCircle
                    className="size-4 motion-safe:animate-spin"
                    aria-hidden="true"
                  />
                )}
                {t(`phase.${view.phase}`)}
              </div>
            )}

            {view.invite && !view.paired && (
              <div className="quick-invitation">
                <div className="rounded-2xl bg-white p-4">
                  <QRCodeSVG
                    value={view.invite}
                    size={176}
                    level="M"
                    title={t("qrCode")}
                  />
                </div>
                <div className="flex min-w-0 flex-col items-start gap-3">
                  <Button size="lg" onClick={() => void copy()}>
                    {copied ? (
                      <Check aria-hidden="true" />
                    ) : (
                      <Copy aria-hidden="true" />
                    )}
                    {t(copied ? "copied" : "copy")}
                  </Button>
                  <p className="text-sm text-muted-foreground">
                    {t("expires", {
                      minutes: Math.max(1, Math.ceil(view.expires / 60)),
                    })}
                  </p>
                </div>
                {showLink && (
                  <div className="col-span-full flex w-full flex-col gap-2">
                    <p className="text-sm">{t("copyFailed")}</p>
                    <Input
                      value={view.invite}
                      readOnly
                      aria-label={t("invite")}
                      onFocus={(event) => event.target.select()}
                    />
                  </div>
                )}
              </div>
            )}

            {(active || view.phase === "complete") && (
              <div className="space-y-3">
                <Progress value={progress} aria-label={t("progress")} />
                <div className="flex justify-between gap-3 text-sm tabular-nums text-muted-foreground">
                  <span>
                    {size(view.bytes, i18n.language)} /{" "}
                    {size(view.file?.size ?? 0, i18n.language)}
                  </span>
                  <span>
                    {active && view.rate > 0
                      ? t("perSecond", { rate: size(view.rate, i18n.language) })
                      : `${Math.floor(progress)}%`}
                  </span>
                </div>
              </div>
            )}

            <div className="flex flex-wrap gap-2">
              {view.role === "receiver" && view.phase === "offered" && (
                <>
                  <Button
                    size="lg"
                    onClick={() => void engine.current?.accept()}
                  >
                    <ArrowDownToLine aria-hidden="true" />
                    {t("accept")}
                  </Button>
                  <Button
                    size="lg"
                    variant="outline"
                    onClick={() =>
                      void engine.current
                        ?.decline()
                        .catch((reason) =>
                          engine.current?.fail(codeFor(reason)),
                        )
                    }
                  >
                    {t("decline")}
                  </Button>
                </>
              )}
              {view.download && (
                <Button size="lg" asChild>
                  <a
                    href={view.download}
                    download={safeName(view.file?.name ?? "file")}
                    onClick={() => engine.current?.markSaved()}
                  >
                    <ArrowDownToLine aria-hidden="true" />
                    {t("save")}
                  </a>
                </Button>
              )}
              {canSelect && (
                <Button size="lg" onClick={() => input.current?.click()}>
                  <Upload aria-hidden="true" />
                  {t("again")}
                </Button>
              )}
              {active && (
                <Button
                  variant="outline"
                  onClick={() =>
                    void engine.current
                      ?.cancel()
                      .catch((reason) => engine.current?.fail(codeFor(reason)))
                  }
                >
                  <X aria-hidden="true" />
                  {t("cancel")}
                </Button>
              )}
              <Button variant="ghost" onClick={reset}>
                {t(view.phase === "error" ? "startAgain" : "end")}
              </Button>
            </div>
            {!["complete", "declined", "cancelled", "error"].includes(
              view.phase,
            ) && (
              <p className="text-xs text-muted-foreground">{t("keepOpen")}</p>
            )}
          </>
        )}
        <input
          hidden
          type="file"
          ref={input}
          onChange={(event) => {
            const file = event.target.files?.[0];
            event.target.value = "";
            void select(file);
          }}
        />
      </main>
    </div>
  );
}
