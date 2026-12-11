"use client";

import { registerTranslations, useTranslation } from "@assemble/display";
import { cn } from "cn";
import { BellIcon } from "lucide-react";
import { type ReactNode, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type {
  SystemNotification,
  SystemNotificationRead,
} from "../lib/system-notifications";
import en from "../locales/system.en.json";
import zh from "../locales/system.zh-CN.json";
import { Button } from "./button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "./dialog";
import { Empty, EmptyDescription, EmptyHeader } from "./empty";
import { ErrorToast } from "./sonner";

registerTranslations("systemNotifications", { "zh-CN": zh, en });

function bytes(value: number, language: string) {
  const units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
  const unit = Math.min(
    units.length - 1,
    Math.max(0, Math.floor(Math.log(Math.max(1, value)) / Math.log(1024))),
  );
  return `${new Intl.NumberFormat(language, { maximumFractionDigits: unit ? 1 : 0 }).format(value / 1024 ** unit)} ${units[unit]}`;
}

export function SystemNotificationCenter({
  items,
  loading = false,
  error = false,
  pending = false,
  readError = false,
  onRead,
  onNavigate,
  canNavigate,
  timeZone,
  triggerContainer,
}: {
  items: SystemNotification[];
  loading?: boolean;
  error?: boolean;
  pending?: boolean;
  readError?: boolean;
  onRead: (items: SystemNotificationRead[]) => Promise<void> | void;
  onNavigate: (item: SystemNotification) => void;
  canNavigate?: (item: SystemNotification) => boolean;
  timeZone?: string;
  triggerContainer?: HTMLElement | null;
}) {
  const { t } = useTranslation("systemNotifications");
  const [open, setOpen] = useState(false);
  const navigation = useRef(false);
  const unread = items.filter((item) => !item.readAt);
  const selection = (selected: SystemNotification[]) =>
    selected.map((item) => ({ id: item.id, revision: item.revision }));
  const trigger = (
    <DialogTrigger asChild>
      <Button
        variant="ghost"
        size="icon"
        className="relative pointer-coarse:min-h-11 pointer-coarse:min-w-11"
        aria-label={t(unread.length ? "unreadLabel" : "title")}
      >
        <BellIcon aria-hidden="true" />
        {unread.length > 0 && (
          <span
            aria-hidden="true"
            className="absolute top-1 right-1 size-1.5 rounded-full bg-primary"
          />
        )}
      </Button>
    </DialogTrigger>
  );
  return (
    <Dialog open={open} onOpenChange={setOpen}>
      {/* 只移动铃铛，保持通知弹窗与进行中的已读操作。 */}
      {triggerContainer === undefined
        ? trigger
        : triggerContainer
          ? createPortal(trigger, triggerContainer)
          : null}
      <DialogContent
        className="flex max-h-[min(40rem,calc(100dvh-2rem))] flex-col gap-0 overflow-hidden p-0 sm:max-w-lg"
        onCloseAutoFocus={(event) => {
          if (navigation.current) {
            event.preventDefault();
            navigation.current = false;
          }
        }}
      >
        <DialogHeader className="flex-row items-center justify-between gap-4 p-4 pr-12">
          <DialogTitle>{t("title")}</DialogTitle>
          <DialogDescription className="sr-only">
            {t("description")}
          </DialogDescription>
          {unread.length > 0 && (
            <Button
              variant="ghost"
              size="default"
              disabled={pending}
              onClick={() => void onRead(selection(unread))}
            >
              {t("readAll")}
            </Button>
          )}
        </DialogHeader>
        <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain px-4 pb-4">
          <SystemNotificationsList
            items={items}
            loading={loading}
            error={error}
            pending={pending}
            readError={readError}
            onRead={onRead}
            canNavigate={canNavigate}
            timeZone={timeZone}
            onNavigate={(item) => {
              navigation.current = true;
              setOpen(false);
              onNavigate(item);
            }}
          />
        </div>
      </DialogContent>
    </Dialog>
  );
}

export function SystemNotificationsList({
  items,
  loading = false,
  error = false,
  pending = false,
  readError = false,
  onRead,
  onNavigate,
  canNavigate,
  timeZone,
  label,
  emptyLabel,
  renderAction,
}: {
  items: SystemNotification[];
  loading?: boolean;
  error?: boolean;
  pending?: boolean;
  readError?: boolean;
  onRead: (items: SystemNotificationRead[]) => Promise<void> | void;
  onNavigate: (item: SystemNotification) => void;
  canNavigate?: (item: SystemNotification) => boolean;
  timeZone?: string;
  label?: string;
  emptyLabel?: string;
  renderAction?: (item: SystemNotification) => ReactNode;
}) {
  const { t, i18n } = useTranslation("systemNotifications");
  const language = i18n.resolvedLanguage || i18n.language;
  const selection = (selected: SystemNotification[]) =>
    selected.map((item) => ({ id: item.id, revision: item.revision }));
  function text(item: SystemNotification): {
    title: string;
    body: string;
    action: string;
  } {
    const content = item.content;
    switch (content.type) {
      case "storageBudget":
        return {
          title: t(item.level === "error" ? "storageFull" : "storageBudget"),
          body: t("storageBudgetBody", {
            used: bytes(content.usedBytes, language),
            budget: bytes(content.budgetBytes, language),
            percent: content.warningPercent,
          }),
          action: t("storageAction"),
        };
      case "storageDisk":
        return {
          title: t("storageDisk"),
          body: t("storageDiskBody", {
            available: bytes(content.availableBytes, language),
          }),
          action: t("storageAction"),
        };
      case "storageUnavailable":
        return {
          title: t("storageUnavailable"),
          body: "",
          action: t("storageAction"),
        };
      case "transferReceived":
        return {
          title: t("transferReceived", { name: content.name }),
          body: t("receivedFrom", {
            peer: content.peer,
            size: bytes(content.size, language),
          }),
          action: t("openFolder"),
        };
      case "transferFailed":
        return {
          title: t(content.localDiskFull ? "localDiskFull" : "transferFailed"),
          body: content.name,
          action: t("transferAction"),
        };
      case "downloadFailed":
        return {
          title: t(content.localDiskFull ? "localDiskFull" : "downloadFailed"),
          body: content.name,
          action: t("downloadAction"),
        };
      case "sessionExpired":
        return {
          title: t("sessionExpired"),
          body: t("sessionExpiredBody"),
          action: t(item.resolvedAt ? "accountViewAction" : "accountAction"),
        };
    }
  }

  const date = new Intl.DateTimeFormat(language, {
    dateStyle: "short",
    timeStyle: "short",
    ...(timeZone ? { timeZone } : {}),
  });
  return (
    <>
      <ErrorToast message={error ? t("error") : null} />
      <ErrorToast message={readError ? t("readError") : null} />
      {loading && items.length === 0 ? (
        <p role="status" className="py-6 text-sm text-muted-foreground">
          {t("loading")}
        </p>
      ) : items.length === 0 && !error ? (
        <Empty className="py-6">
          <EmptyHeader>
            <EmptyDescription>{emptyLabel ?? t("empty")}</EmptyDescription>
          </EmptyHeader>
        </Empty>
      ) : (
        <ul
          className="@container flex flex-col divide-y"
          aria-label={label ?? t("title")}
        >
          {items.map((item) => {
            const message = text(item),
              action = renderAction?.(item);
            return (
              <li
                key={item.id}
                id={`system-message-${item.id}`}
                className="flex flex-col gap-3 py-4 @2xl:flex-row @2xl:items-center @2xl:gap-6"
              >
                <div className="flex min-w-0 flex-1 flex-col gap-2">
                  <div className="flex items-start gap-2">
                    {!item.readAt ? (
                      <span
                        aria-hidden="true"
                        className="mt-1.5 size-1.5 shrink-0 rounded-full bg-primary"
                      />
                    ) : null}
                    <span
                      className={cn(
                        "min-w-0 break-words text-sm",
                        !item.readAt && "font-medium",
                        !item.resolvedAt &&
                          (item.level === "error"
                            ? "text-destructive"
                            : item.level === "warning"
                              ? "text-warning"
                              : undefined),
                      )}
                    >
                      {message.title}
                    </span>
                  </div>
                  {message.body &&
                  (!item.resolvedAt ||
                    [
                      "downloadFailed",
                      "transferFailed",
                      "transferReceived",
                    ].includes(item.content.type)) ? (
                    <p className="break-words text-sm text-muted-foreground">
                      {message.body}
                    </p>
                  ) : null}
                  <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                    {item.resolvedAt &&
                    item.content.type !== "transferReceived" ? (
                      <span>
                        {t(
                          item.content.type === "transferFailed" ||
                            item.content.type === "downloadFailed"
                            ? "handled"
                            : "resolved",
                        )}
                      </span>
                    ) : null}
                    <time dateTime={item.updatedAt}>
                      {date.format(new Date(item.updatedAt))}
                    </time>
                  </div>
                </div>
                <div className="flex shrink-0 flex-wrap items-center justify-end gap-2">
                  {action !== undefined ? (
                    action
                  ) : !canNavigate || canNavigate(item) ? (
                    <Button
                      variant="ghost"
                      size="default"
                      className="pointer-coarse:min-h-11"
                      onClick={() => {
                        if (!item.readAt) void onRead(selection([item]));
                        onNavigate(item);
                      }}
                    >
                      {message.action}
                    </Button>
                  ) : null}
                  {!item.readAt ? (
                    <Button
                      variant="ghost"
                      size="default"
                      className="pointer-coarse:min-h-11"
                      disabled={pending}
                      onClick={() => void onRead(selection([item]))}
                    >
                      {t("read")}
                    </Button>
                  ) : null}
                </div>
              </li>
            );
          })}
        </ul>
      )}
    </>
  );
}
