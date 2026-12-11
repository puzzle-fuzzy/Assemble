// 一个账户一份文本；读回只更新基线，较新的本机草稿不能被旧请求覆盖。

import { Button } from "@assemble/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@assemble/ui/dialog";
import { useAutoRefresh } from "@assemble/ui/hooks/use-auto-refresh";
import { Textarea } from "@assemble/ui/textarea";
import {
  type ReactNode,
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
} from "react";
import { toBridgeError } from "@/lib/bridge";
import { uiText, useDesktopTranslation } from "@/lib/i18n";
import {
  SHARED_TEXT_MAX_BYTES,
  type SharedText,
  type SharedTextBridge,
} from "@/lib/shared-text";
import { sharedTextText as t } from "@/lib/shared-text-i18n";

const bytes = (text: string) => new TextEncoder().encode(text).byteLength;
interface PendingWrite {
  input: SharedText;
  baseText: string;
  conflict: boolean;
  retryReady: boolean;
}
interface EditorState {
  server: SharedText | null;
  draft: string;
  pending: PendingWrite | null;
  conflict: SharedText | null;
  saving: boolean;
  failed: boolean;
}

export function SharedTextDialog({
  source,
  open,
  onOpenChange,
  onRestoreFocus,
  onOpenAccount,
}: {
  source: SharedTextBridge | null;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onRestoreFocus: () => void;
  onOpenAccount: () => void;
}) {
  useDesktopTranslation();
  const renderContent = (contents: ReactNode) => (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        className="max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-lg"
        {...(source ? { "aria-describedby": undefined } : {})}
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          onRestoreFocus();
        }}
      >
        <DialogHeader className="pr-8">
          <DialogTitle>{t("title")}</DialogTitle>
          {!source && (
            <DialogDescription>{t("signInRequired")}</DialogDescription>
          )}
        </DialogHeader>
        {contents}
      </DialogContent>
    </Dialog>
  );
  return source ? (
    <SharedTextEditor
      source={source}
      active={open}
      renderContent={renderContent}
    />
  ) : (
    renderContent(
      <Button className="justify-self-start" onClick={onOpenAccount}>
        {uiText("accountCenter")}
      </Button>,
    )
  );
}

// 对话框关闭时只卸载可见内容，已提交的写入和本机草稿由同一账户的编辑器继续持有。
export function SharedTextEditor({
  source,
  active,
  renderContent,
}: {
  source: SharedTextBridge;
  active: boolean;
  renderContent?: (editor: ReactNode) => ReactNode;
}) {
  useDesktopTranslation();
  const statusId = useId();
  const [visible, setVisible] = useState(document.visibilityState !== "hidden");
  const [view, setView] = useState<EditorState>({
    server: null,
    draft: "",
    pending: null,
    conflict: null,
    saving: false,
    failed: false,
  });
  const state = useRef(view);
  const alive = useRef(false);
  const edit = useRef(0);
  const writeEpoch = useRef(0);
  const writing = useRef(false);
  const reading = useRef(false);
  const queuedRead = useRef(false);
  const readAgain = useRef<(retry?: boolean, force?: boolean) => Promise<void>>(
    async () => {},
  );
  const change = useCallback((patch: Partial<EditorState>) => {
    state.current = { ...state.current, ...patch };
    if (alive.current) setView(state.current);
  }, []);

  const save = useCallback(
    async (retry = false) => {
      if (!alive.current || writing.current || state.current.conflict) return;
      if (
        state.current.pending &&
        (!retry || !state.current.pending.retryReady)
      )
        return;
      writing.current = true;
      let reconcile = false;
      try {
        for (;;) {
          const current = state.current;
          if (
            !alive.current ||
            !current.server ||
            current.conflict ||
            bytes(current.draft) > SHARED_TEXT_MAX_BYTES
          )
            return;
          const old = current.pending;
          if (!old && current.draft === current.server.text) return;
          const input = old?.input ?? {
            text: current.draft,
            version: current.server.version,
          };
          const baseText = old?.baseText ?? current.server.text;
          writeEpoch.current++;
          change({ saving: true, failed: false });
          try {
            const result = await source.put(input);
            if (!alive.current) return;
            if (result.text !== input.text || result.version < input.version)
              throw { code: "INVALID_RESPONSE" };
            // 不把发送时的文字写回编辑框；用户在等待期间可能已经输入下一段。
            change({ server: result, pending: null, failed: false });
          } catch (error) {
            if (!alive.current) return;
            change({
              pending: {
                input,
                baseText,
                conflict: toBridgeError(error).code === "VERSION_CONFLICT",
                retryReady: false,
              },
              failed: true,
            });
            reconcile = true;
            return;
          }
        }
      } finally {
        writing.current = false;
        if (alive.current) {
          change({ saving: false });
          if (reconcile) void readAgain.current(false, true);
        }
      }
    },
    [source, change],
  );

  const read = useCallback(
    async (retry = false, force = false) => {
      if (!alive.current || writing.current) return;
      if (reading.current) {
        if (force) queuedRead.current = true;
        return;
      }
      reading.current = true;
      const startedEdit = edit.current;
      const startedWrite = writeEpoch.current;
      const uncertain = state.current.pending;
      try {
        const remote = await source.get();
        if (
          !alive.current ||
          writing.current ||
          startedWrite !== writeEpoch.current ||
          uncertain !== state.current.pending
        )
          return;
        const current = state.current;
        if (!uncertain && startedEdit !== edit.current) return;
        if (current.server && remote.version < current.server.version) return;
        if (!current.server) {
          change({ server: remote, draft: remote.text, failed: false });
          return;
        }
        if (uncertain) {
          if (remote.text === uncertain.input.text) {
            change({
              server: remote,
              pending: null,
              conflict: null,
              failed: false,
            });
            void save();
          } else if (
            !uncertain.conflict &&
            remote.version === uncertain.input.version &&
            remote.text === uncertain.baseText
          ) {
            // 尚未观察到写入；交给失败退避重试原提交，避免 PUT 故障时形成紧循环。
            change({
              server: remote,
              pending: { ...uncertain, retryReady: true },
              failed: true,
            });
            if (retry) void save(true);
          } else
            change({
              server: remote,
              pending: null,
              conflict: remote,
              failed: false,
            });
        } else if (current.conflict) {
          change({
            server: remote,
            conflict: remote.text === current.draft ? null : remote,
            failed: false,
          });
        } else if (current.draft === current.server.text) {
          change({ server: remote, draft: remote.text, failed: false });
        } else if (remote.text === current.draft) {
          change({ server: remote, failed: false });
        } else if (
          remote.version !== current.server.version ||
          remote.text !== current.server.text
        ) {
          change({ server: remote, conflict: remote, failed: false });
        } else {
          change({ failed: false });
          void save();
        }
      } catch {
        if (
          alive.current &&
          startedWrite === writeEpoch.current &&
          uncertain === state.current.pending
        )
          change({ failed: true });
      } finally {
        reading.current = false;
        if (queuedRead.current && alive.current) {
          queuedRead.current = false;
          void readAgain.current(false, true);
        }
      }
    },
    [source, change, save],
  );
  readAgain.current = read;
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  useEffect(() => {
    const changed = () => setVisible(document.visibilityState !== "hidden");
    document.addEventListener("visibilitychange", changed);
    return () => document.removeEventListener("visibilitychange", changed);
  }, []);
  useEffect(() => {
    if (!active || !visible) return;
    void read();
  }, [active, read, visible]);
  useAutoRefresh(async () => read(true, true), {
    enabled: active && visible,
    identity: source,
    resources: ["sharedText"],
    failed: view.failed,
  });

  const oversized = bytes(view.draft) > SHARED_TEXT_MAX_BYTES;
  const unsaved =
    view.server !== null &&
    (view.draft !== view.server.text || view.pending !== null);
  const status = oversized
    ? "tooLong"
    : view.conflict
      ? "conflict"
      : view.failed
        ? unsaved
          ? "offlineDraft"
          : "offline"
        : view.server === null
          ? "loading"
          : view.saving || unsaved
            ? "saving"
            : "synced";
  const editor = (
    <div className="flex min-h-0 flex-col gap-3">
      <Textarea
        aria-label={t("title")}
        aria-describedby={statusId}
        aria-invalid={oversized}
        readOnly={view.server === null}
        value={view.draft}
        spellCheck={false}
        className="min-h-36 max-h-[calc(100dvh-10rem)] resize-y font-mono"
        rows={7}
        onChange={(event) => {
          if (!state.current.server) return;
          edit.current++;
          change({ draft: event.target.value });
          void save();
        }}
      />
      <p
        id={statusId}
        role="status"
        aria-live="polite"
        className="text-sm text-muted-foreground"
      >
        {t(status)}
      </p>
      {view.conflict && (
        <div className="flex flex-col gap-2">
          <details>
            <summary className="cursor-pointer text-sm">
              {t("otherText")}
            </summary>
            <pre className="max-h-48 overflow-auto whitespace-pre-wrap break-words rounded-md border p-3 text-sm">
              {view.conflict.text}
            </pre>
          </details>
          <div className="flex flex-wrap gap-2">
            <Button
              variant="outline"
              disabled={oversized}
              onClick={() => {
                edit.current++;
                change({ conflict: null, pending: null, failed: false });
                void save();
              }}
            >
              {t("keepMine")}
            </Button>
            <Button
              variant="outline"
              onClick={() => {
                const remote = state.current.conflict;
                if (!remote) return;
                edit.current++;
                change({
                  server: remote,
                  draft: remote.text,
                  conflict: null,
                  pending: null,
                  failed: false,
                });
              }}
            >
              {t("useOther")}
            </Button>
          </div>
        </div>
      )}
    </div>
  );
  return renderContent ? renderContent(editor) : editor;
}
