import { useDisplayPreferences } from "@assemble/display";
import {
  CircleCheckIcon,
  InfoIcon,
  Loader2Icon,
  OctagonXIcon,
  TriangleAlertIcon,
} from "lucide-react";
import { useEffect, useId, useRef } from "react";
import { Toaster as Sonner, type ToasterProps, toast } from "sonner";
import { useUiTranslation } from "../lib/i18n";

const Toaster = ({ ...props }: ToasterProps) => {
  const { resolvedTheme } = useDisplayPreferences();
  const { t } = useUiTranslation();
  return (
    <Sonner
      theme={resolvedTheme}
      containerAriaLabel={t("notifications")}
      className="toaster group"
      icons={{
        success: <CircleCheckIcon className="size-4" />,
        info: <InfoIcon className="size-4" />,
        warning: <TriangleAlertIcon className="size-4" />,
        error: <OctagonXIcon className="size-4" />,
        loading: <Loader2Icon className="size-4 animate-spin" />,
      }}
      style={
        {
          "--normal-bg": "var(--popover)",
          "--normal-text": "var(--popover-foreground)",
          "--normal-border": "var(--border)",
          "--border-radius": "var(--radius)",
        } as React.CSSProperties
      }
      toastOptions={{
        closeButtonAriaLabel: t("closeToast"),
        classNames: {
          toast: "cn-toast",
        },
      }}
      {...props}
    />
  );
};

/** 状态推送与异步操作共用一条通知；重渲染不重复弹出，组件卸载时清理。 */
function ErrorToast({
  message,
  description,
  onDismiss,
}: {
  message: string | null;
  description?: string;
  onDismiss?: () => void;
}) {
  const id = useId();
  const currentToast = useRef<string | null>(null);
  const sequence = useRef(0);
  const dismiss = useRef(onDismiss);
  dismiss.current = onDismiss;
  useEffect(() => {
    if (!message) {
      if (currentToast.current !== null) {
        toast.dismiss(currentToast.current);
        currentToast.current = null;
      }
      return;
    }
    // 错误恢复后再失败用新标识，避免上一条的退出动画关闭新通知；换语言则原位更新。
    const toastId = currentToast.current ?? `${id}-${++sequence.current}`;
    currentToast.current = toastId;
    // Sonner 的退出动画也会触发回调；只有用户首次关闭才确认原生通知。
    let active = true;
    toast.error(message, {
      id: toastId,
      description,
      closeButton: true,
      duration: Number.POSITIVE_INFINITY,
      onDismiss: () => {
        if (!active) return;
        active = false;
        dismiss.current?.();
      },
    });
    return () => {
      active = false;
    };
  }, [id, message, description]);
  useEffect(
    () => () => {
      if (currentToast.current !== null) toast.dismiss(currentToast.current);
    },
    [],
  );
  return null;
}

export { ErrorToast, Toaster, toast };
