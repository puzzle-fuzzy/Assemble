import { Button } from "@assemble/ui/button";
import { Card, CardContent, CardHeader } from "@assemble/ui/card";
import { useAutoRefresh } from "@assemble/ui/hooks/use-auto-refresh";
import type {
  SystemNotification,
  SystemNotificationRead,
  SystemNotifications,
} from "@assemble/ui/lib/system-notifications";
import { useSidebar } from "@assemble/ui/sidebar";
import { ErrorToast } from "@assemble/ui/sonner";
import { SystemNotificationsList } from "@assemble/ui/system-notifications";
import { BellIcon } from "lucide-react";
import {
  createContext,
  type ReactNode,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";
import { type Bridge, toBridgeError } from "@/lib/bridge";
import { useDesktopTranslation } from "@/lib/i18n";
import { messageFor } from "@/lib/messages";

type MessagesState = {
  source: Bridge;
  items: SystemNotification[];
  error: boolean;
  pending: boolean;
  readError: boolean;
  read: (items: SystemNotificationRead[]) => Promise<void>;
};
const MessagesContext = createContext<MessagesState | null>(null);
function useMessages() {
  const context = useContext(MessagesContext);
  if (!context) throw new Error("messages provider missing");
  return context;
}

export function DesktopMessagesProvider({
  source,
  scope,
  view,
  children,
}: {
  source: Bridge;
  scope: string;
  view?: SystemNotifications;
  children: ReactNode;
}) {
  // 换账户后旧请求只结束自己的锁，不向新账户回写错误或进行中状态。
  const generation = useMemo(
    () => ({ scope, source, mounted: true, active: false, syncing: false }),
    [scope, source],
  );
  const latest = useRef(generation);
  latest.current = generation;
  const [status, setStatus] = useState({
    generation,
    error: false,
    readError: false,
    pending: false,
  });
  const update = useCallback(
    (
      patch: Partial<Pick<typeof status, "error" | "readError" | "pending">>,
    ) => {
      if (generation.mounted && latest.current === generation)
        setStatus((previous) => ({
          ...(previous.generation === generation
            ? previous
            : { generation, error: false, readError: false, pending: false }),
          ...patch,
        }));
    },
    [generation],
  );
  useEffect(() => {
    generation.mounted = true;
    return () => {
      generation.mounted = false;
    };
  }, [generation]);
  const refresh = useCallback(async () => {
    if (
      latest.current !== generation ||
      !generation.mounted ||
      generation.active ||
      generation.syncing
    )
      return;
    generation.syncing = true;
    try {
      await source.systemNotificationsRefresh();
      update({ error: false });
    } catch {
      update({ error: true });
    } finally {
      generation.syncing = false;
    }
  }, [generation, source, update]);
  const current =
    status.generation === generation
      ? status
      : { error: false, readError: false, pending: false };
  useAutoRefresh(refresh, {
    identity: generation,
    resources: ["systemNotifications"],
    failed: current.error || view?.available === false,
  });
  async function read(items: SystemNotificationRead[]) {
    if (
      generation.active ||
      !generation.mounted ||
      latest.current !== generation
    )
      return;
    generation.active = true;
    update({ pending: true, readError: false });
    try {
      await source.systemNotificationsRead(items);
    } catch {
      update({ readError: true });
    } finally {
      generation.active = false;
      update({ pending: false });
    }
  }
  return (
    <MessagesContext.Provider
      value={{
        source,
        items: view?.items ?? [],
        error: current.error || view?.available === false,
        pending: current.pending,
        readError: current.readError,
        read,
      }}
    >
      {children}
    </MessagesContext.Provider>
  );
}

export function DesktopNotificationPlacement({
  headerHost,
  sidebarHost,
  canCollapse,
  onOpen,
  active,
}: {
  headerHost: HTMLElement | null;
  sidebarHost: HTMLElement | null;
  canCollapse: boolean;
  onOpen: () => void;
  active: boolean;
}) {
  const { t } = useDesktopTranslation();
  const { items } = useMessages();
  const { isMobile, open } = useSidebar();
  const host = !isMobile && (!canCollapse || open) ? sidebarHost : headerHost;
  const unread = items.some((item) => !item.readAt);
  return host
    ? createPortal(
        <Button
          variant={active ? "secondary" : "ghost"}
          size="icon"
          className="relative pointer-coarse:min-h-11 pointer-coarse:min-w-11"
          aria-label={t(unread ? "unreadMessages" : "messages")}
          aria-controls="view-messages"
          aria-current={active ? "page" : undefined}
          onClick={onOpen}
        >
          <BellIcon aria-hidden="true" />
          {unread ? (
            <span
              aria-hidden="true"
              className="absolute top-1 right-1 size-1.5 rounded-full bg-primary"
            />
          ) : null}
        </Button>,
        host,
      )
    : null;
}

function useMounted() {
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  return mounted;
}
function ReceivedFileAction({
  item,
  available,
}: {
  item: SystemNotification;
  available: boolean;
}) {
  const { t } = useDesktopTranslation();
  const { source, read } = useMessages();
  const mounted = useMounted();
  const [pending, setPending] = useState(false),
    [error, setError] = useState<string | null>(null);
  const running = useRef(false);
  const content = item.content;
  if (content.type !== "transferReceived") return null;
  const transferId = content.transferId;
  async function reveal() {
    if (running.current) return;
    running.current = true;
    setPending(true);
    setError(null);
    try {
      await source.revealReceived(transferId);
      if (mounted.current && !item.readAt)
        await read([{ id: item.id, revision: item.revision }]);
    } catch (failure) {
      if (mounted.current) setError(messageFor(toBridgeError(failure)));
    } finally {
      running.current = false;
      if (mounted.current) setPending(false);
    }
  }
  return (
    <>
      <ErrorToast message={error} />
      <Button
        variant="outline"
        className="pointer-coarse:min-h-11"
        disabled={pending || !available}
        title={!available ? t("receivedFileUnavailable") : undefined}
        onClick={() => void reveal()}
      >
        {t("openReceivedFolder")}
      </Button>
    </>
  );
}

export function DesktopMessagesPage({
  onNavigate,
  canNavigate,
  onShowTransfers,
  transferCount = 0,
}: {
  onNavigate: (item: SystemNotification) => void;
  canNavigate: (item: SystemNotification) => boolean;
  onShowTransfers: () => void;
  transferCount?: number;
}) {
  const { t } = useDesktopTranslation();
  const { source, items, error, readError, pending, read } = useMessages();
  const mounted = useMounted();
  const [sending, setSending] = useState(false),
    [sendError, setSendError] = useState<string | null>(null);
  const starting = useRef(false);
  const unread = items.filter((item) => !item.readAt);
  async function send() {
    if (starting.current) return;
    starting.current = true;
    setSending(true);
    setSendError(null);
    try {
      await source.startSend();
    } catch (failure) {
      if (mounted.current) setSendError(messageFor(toBridgeError(failure)));
    } finally {
      starting.current = false;
      if (mounted.current) setSending(false);
    }
  }
  return (
    <Card>
      <ErrorToast message={sendError} />
      <CardHeader className="flex flex-row flex-wrap items-center justify-end gap-2">
        {unread.length ? (
          <Button
            variant="ghost"
            className="pointer-coarse:min-h-11"
            disabled={pending}
            onClick={() =>
              void read(
                unread.map((item) => ({
                  id: item.id,
                  revision: item.revision,
                })),
              )
            }
          >
            {t("markAllMessagesRead")}
          </Button>
        ) : null}
        {transferCount > 0 ? (
          <Button
            variant="outline"
            className="pointer-coarse:min-h-11"
            onClick={onShowTransfers}
          >
            {t("transferTasksCount", { count: transferCount })}
          </Button>
        ) : null}
        <Button
          variant="outline"
          className="pointer-coarse:min-h-11"
          disabled={sending}
          onClick={() => void send()}
        >
          {t("sendFiles")}
        </Button>
      </CardHeader>
      <CardContent>
        <SystemNotificationsList
          items={items}
          label={t("messages")}
          emptyLabel={t("noMessages")}
          error={error}
          readError={readError}
          pending={pending}
          onRead={read}
          onNavigate={onNavigate}
          canNavigate={canNavigate}
          renderAction={(item) =>
            item.content.type === "transferReceived" ? (
              <ReceivedFileAction item={item} available={canNavigate(item)} />
            ) : undefined
          }
        />
      </CardContent>
    </Card>
  );
}
