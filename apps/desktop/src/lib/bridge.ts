// 与 Rust 壳通信的唯一通道。
//
// 界面没有通用的网络或文件能力：只能调用这里列出的几个具名命令，
// 并接收 Rust 主动推来的状态。命令名与参数名必须和 `src-tauri/src/commands.rs` 一致。

import type { ImageLoader, MediaClient, MediaScope } from "@assemble/media";
import {
  isMediaActorCredits,
  isMediaCandidate,
  isMediaCapabilities,
  isMediaEntry,
  isMediaGallery,
  isMediaJob,
  isMediaList,
} from "@assemble/media/guard";
import {
  isTrashBatch,
  isTrashDetail,
  isTrashListing,
  isTrashPreview,
  isTrashPurged,
  isTrashRestored,
  isTrashRestorePreview,
  type TrashSource,
} from "@assemble/ui/lib/drive-trash";
import {
  type DriveTreeSource,
  isDriveEntry,
  isDriveFolder,
  isDriveTreeListing,
} from "@assemble/ui/lib/drive-tree";
import {
  isFilePreview,
  type PreviewResource,
} from "@assemble/ui/lib/file-preview";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import {
  isPlannerAgendaPage,
  isPlannerContact,
  isPlannerContacts,
  isScheduleParticipants,
  isScheduleView,
  isSnapshot,
  isUpdateView,
} from "@/lib/guard";
import {
  isLocalSite,
  isLocalSites,
  type LocalSitesBridge,
} from "@/lib/local-sites";
import { isMemo, isMemoList, type MemoBridge } from "@/lib/memos";
import {
  isAudioPlayback,
  isClipboardStatus,
  isRemotePoll,
  isRemoteSession,
  type RemoteBridge,
} from "@/lib/remote";
import { isSharedText, type SharedTextBridge } from "@/lib/shared-text";
import type {
  LaunchState,
  PlannerAgendaPage,
  PlannerAgendaQuery,
  PlannerContact,
  ReminderContent,
  ScheduleContent,
  ScheduleParticipants,
  ScheduleView,
  Snapshot,
  UpdateView,
} from "@/lib/types";
import {
  type DownloadInput,
  type DownloadPreview,
  isDownloadPreview,
} from "./downloads";

export type { UnlistenFn } from "@tauri-apps/api/event";

/** 状态变化时 Rust 发来的事件名。 */
export const SNAPSHOT_EVENT = "assemble://snapshot";
export const MAIN_WINDOW_MAXIMIZED_EVENT = "assemble://main-window-maximized";

/** 命令没有完成。`code` 是稳定错误码，`message` 仅供诊断，不显示给用户。 */
export class BridgeError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(message);
    this.name = "BridgeError";
    this.code = code;
  }
}

export type AboutLink = "service" | "repository" | "developer";

export interface Bridge {
  openAboutLink(target: AboutLink): Promise<void>;
  mainWindowAlwaysOnTop(enabled?: boolean): Promise<boolean>;
  mainWindowIsMaximized(): Promise<boolean>;
  mainWindowMinimize(): Promise<void>;
  mainWindowToggleMaximize(): Promise<void>;
  mainWindowClose(): Promise<void>;
  subscribeMainWindowMaximized(
    listener: (maximized: boolean) => void,
  ): Promise<UnlistenFn>;
  driveTrash: TrashSource;
  driveTree: DriveTreeSource;
  systemNotificationsRefresh(): Promise<Snapshot>;
  systemNotificationsRead(
    items: import("@assemble/ui/lib/system-notifications").SystemNotificationRead[],
  ): Promise<Snapshot>;
  downloadPrepare(input: DownloadInput): Promise<DownloadPreview>;
  downloadImportHls(
    baseUrl: string | null,
    pageUrl: string | null,
  ): Promise<DownloadPreview | null>;
  downloadStart(
    previewId: string,
    variantId: string,
    fileIds?: number[],
  ): Promise<string>;
  downloadPause(taskId: string): Promise<void>;
  downloadResume(taskId: string): Promise<void>;
  downloadCancelPreparation(): Promise<void>;
  downloadCancel(taskId: string): Promise<void>;
  downloadRetry(taskId: string): Promise<void>;
  downloadSetAssistantAllowed(enabled: boolean): Promise<Snapshot>;
  downloadChooseFolder(): Promise<void>;
  downloadOpen(taskId: string): Promise<void>;
  downloadReveal(taskId: string): Promise<void>;
  snapshot(): Promise<Snapshot>;
  /** 在系统浏览器里登录；命令在登录流程结束后返回。 */
  signIn(): Promise<Snapshot>;
  cancelSignIn(): Promise<void>;
  /** 退出登录；服务端确认撤销之后才返回。 */
  signOut(): Promise<Snapshot>;
  launchAtLogin(): Promise<LaunchState>;
  setLaunchAtLogin(enabled: boolean): Promise<LaunchState>;
  /** 给账户里的另一台设备改名。 */
  renameDevice(deviceId: string, name: string): Promise<Snapshot>;
  /** 移除账户里的另一台设备，它的登录随之撤销。移除自己请用 signOut。 */
  removeDevice(deviceId: string): Promise<Snapshot>;
  /** 让用户挑一个接收文件夹。位置由系统选择器直接交给 Rust，不经过界面。 */
  chooseReceiveFolder(): Promise<Snapshot>;
  /** 回到默认的接收位置（下载/Assemble）。 */
  resetReceiveFolder(): Promise<Snapshot>;
  /** 在访达或资源管理器里显示一个已经收到的文件。界面只给得出传输的标识。 */
  revealReceived(transferId: string): Promise<void>;
  /** 挑要发送的文件，然后打开发送面板。位置由系统选择器直接交给 Rust，不经过界面。 */
  startSend(): Promise<Snapshot>;
  /** 把挑好的文件发给一台设备。返回每一条传输的标识，面板据此盯着进度。 */
  sendToDevice(deviceId: string, draftId: string): Promise<string[]>;
  /** 把挑好的文件存进云盘。返回每一条传输的标识。 */
  sendToDrive(draftId: string): Promise<string[]>;
  /** 关掉发送面板。挑好却没发的文件不再留着。 */
  closeSendPanel(ifIdle?: boolean): Promise<void>;
  /** 向服务端要一份最新的云盘名单。 */
  driveRefresh(): Promise<Snapshot>;
  /** 挑几个文件存进云盘。位置由系统选择器直接交给 Rust，不经过界面。 */
  driveUpload(): Promise<Snapshot>;
  /** 把云盘里的一个文件取回到接收位置。 */
  driveDownload(fileId: string): Promise<Snapshot>;
  drivePreviewAvailable(fileId: string, signal: AbortSignal): Promise<boolean>;
  drivePreview(fileId: string, signal: AbortSignal): Promise<PreviewResource>;
  /** 给云盘文件改名；名字不是本机路径。 */
  driveRename(fileId: string, name: string): Promise<Snapshot>;
  /** 从云盘里删掉一个文件。 */
  driveDelete(fileId: string): Promise<Snapshot>;
  /** 把主窗口叫到前面。发送面板里"请先登录"时用。 */
  openMain(): Promise<void>;
  openPublicMedia(): Promise<void>;
  openRecordLocation(
    resource: "schedule" | "reminder" | "memo",
    id: string,
    label: string,
  ): Promise<void>;
  /** 取消一条传输：还没传完的停下，已经到服务端的撤回。 */
  cancelTransfer(transferId: string): Promise<void>;
  /** 再发一次。只有"文件根本没到服务端"的失败才有用。 */
  retryTransfer(transferId: string): Promise<void>;
  pauseTransfer(transferId: string): Promise<void>;
  resumeTransfer(transferId: string): Promise<void>;
  relocateTransfer(transferId: string): Promise<void>;
  /** 在文件的右键菜单里加入（或去掉）"用 Assemble 发送"。只有 Windows 上的打包运行支持。 */
  setSendMenu(enabled: boolean): Promise<Snapshot>;
  /** 提示看过了，收起来。 */
  dismissNotice(): Promise<Snapshot>;
  /** 向服务端要一份最新的日程名单。 */
  plannerRefresh(): Promise<Snapshot>;
  plannerAgenda(query: PlannerAgendaQuery): Promise<PlannerAgendaPage>;
  plannerContacts(): Promise<PlannerContact[]>;
  plannerContactCreate(name: string): Promise<PlannerContact>;
  scheduleGet(id: string): Promise<ScheduleView>;
  scheduleParticipants(id: string): Promise<ScheduleParticipants>;
  setScheduleParticipants(
    id: string,
    version: number,
    contactIds: string[],
  ): Promise<ScheduleParticipants>;
  /** 新建一条日程。每次提交带一个新的幂等键，重试不会建出两条。 */
  scheduleCreate(content: ScheduleContent): Promise<Snapshot>;
  /** 整份替换一条日程的内容。 */
  scheduleUpdate(
    id: string,
    version: number,
    content: ScheduleContent,
  ): Promise<Snapshot>;
  scheduleComplete(id: string, version: number): Promise<Snapshot>;
  scheduleCancel(id: string, version: number): Promise<Snapshot>;
  /** 完成或取消之后改回进行中。 */
  scheduleReopen(id: string, version: number): Promise<Snapshot>;
  scheduleDelete(id: string, version: number): Promise<Snapshot>;
  reminderCreate(content: ReminderContent): Promise<Snapshot>;
  reminderUpdate(
    id: string,
    version: number,
    content: ReminderContent,
  ): Promise<Snapshot>;
  /** 一条提醒办完了，或者到点之后看过了。 */
  reminderDismiss(id: string, version: number): Promise<Snapshot>;
  reminderCancel(id: string, version: number): Promise<Snapshot>;
  reminderDelete(id: string, version: number): Promise<Snapshot>;
  /** 把几条通知标成已读。 */
  notificationsRead(ids: string[]): Promise<Snapshot>;
  notificationsReadAll(): Promise<Snapshot>;
  /** 点开了一条通知（或者看完收起）：主窗口定位到它。 */
  plannerFocus(notificationId: string | null): Promise<Snapshot>;
  /** 摆出一张新建表单，或者把它收起。 */
  plannerCompose(kind: "reminder" | "schedule" | null): Promise<Snapshot>;
  /** 这台电脑到点时要不要弹提醒。 */
  setPlannerMuted(muted: boolean): Promise<Snapshot>;
  /** 现在就查一次更新；有新版的话等它下载完才返回。不自动更新的构建原样回它的状态。 */
  updateCheck(): Promise<UpdateView>;
  /** 换上已经下载好的新版并重新打开窗口。 */
  updateRestart(): Promise<void>;
  /** 订阅状态变化，返回取消订阅的函数。 */
  subscribe(
    listener: (snapshot: Snapshot) => void,
    onError?: (error: BridgeError) => void,
  ): Promise<UnlistenFn>;
}

export const bridge: Bridge = {
  mainWindowIsMaximized: () =>
    run(async () => {
      const value = await invoke<unknown>("main_window_is_maximized");
      if (typeof value === "boolean") return value;
      throw new BridgeError(
        "INVALID_STATE",
        "the window maximize state is invalid",
      );
    }),
  mainWindowMinimize: () => run(() => invoke<void>("main_window_minimize")),
  mainWindowToggleMaximize: () =>
    run(() => invoke<void>("main_window_toggle_maximize")),
  mainWindowClose: () => run(() => invoke<void>("main_window_close")),
  subscribeMainWindowMaximized: (listener) =>
    listen<unknown>(MAIN_WINDOW_MAXIMIZED_EVENT, (event) => {
      if (typeof event.payload === "boolean") listener(event.payload);
    }),
  mainWindowAlwaysOnTop: (enabled) =>
    run(async () => {
      const value = await invoke<unknown>("main_window_always_on_top", {
        enabled: enabled ?? null,
      });
      if (typeof value === "boolean") return value;
      throw new BridgeError("INVALID_STATE", "the window pin state is invalid");
    }),
  driveTrash: {
    list: (q, page, pageSize, signal) =>
      trashRead(
        "drive_trash_list",
        { q, page, pageSize },
        isTrashListing,
        signal,
      ),
    detail: (id, query, signal) =>
      trashRead("drive_trash_detail", { id, query }, isTrashDetail, signal),
    preview: (target, signal) =>
      mediaInvoke("drive_trash_preview", { target }, isTrashPreview, signal),
    move: (input) => mediaInvoke("drive_trash_move", { input }, isTrashBatch),
    restorePreview: (id, signal) =>
      mediaInvoke(
        "drive_trash_restore_preview",
        { id },
        isTrashRestorePreview,
        signal,
      ),
    restore: (id, input) =>
      mediaInvoke("drive_trash_restore", { id, input }, isTrashRestored),
    purge: (id, version) =>
      mediaInvoke("drive_trash_purge", { id, version }, isTrashPurged),
  },
  driveTree: {
    list: async (query, signal, remember = false) => {
      if (signal?.aborted)
        throw new BridgeError("CANCELLED", "drive query cancelled");
      const requestId = crypto.randomUUID();
      const close = () => {
        void invoke("drive_tree_cancel", { requestId }).catch(() => {});
      };
      signal?.addEventListener("abort", close, { once: true });
      try {
        return await mediaInvoke(
          "drive_tree_list",
          { query, remember, requestId },
          isDriveTreeListing,
          signal,
        );
      } finally {
        signal?.removeEventListener("abort", close);
        close();
      }
    },
    create: (input) =>
      mediaInvoke("drive_folder_create", { input }, isDriveFolder),
    rename: (kind, id, input) =>
      mediaInvoke("drive_tree_rename", { kind, id, input }, isDriveEntry),
    move: (input) => mediaInvoke("drive_tree_move", { input }, isDriveEntry),
    remove: (kind, id, version) =>
      run(() => invoke<void>("drive_tree_delete", { kind, id, version })),
    upload: (parentId) =>
      checked(() => invoke<unknown>("drive_tree_upload", { parentId })),
  },
  downloadPrepare: async (input) => {
    if (input.magnetNetwork !== undefined && input.kind !== "magnet")
      throw new BridgeError(
        "DOWNLOAD_INVALID_SOURCE",
        "Invalid download network mode",
      );
    const preview = requireDownloadPreview(
      await invoke<unknown>("download_prepare", { input }),
    );
    return preview;
  },
  downloadImportHls: async (baseUrl, pageUrl) => {
    const value = await invoke<unknown>("download_import_hls", {
      baseUrl,
      pageUrl,
    });
    return value === null ? null : requireDownloadPreview(value);
  },
  downloadStart: async (previewId, variantId, fileIds = []) => {
    const value = await invoke<unknown>("download_start", {
      previewId,
      variantId,
      fileIds,
    });
    if (typeof value !== "string" || !/^[a-f0-9]{32}$/.test(value))
      throw new BridgeError("INVALID_RESPONSE", "invalid download identifier");
    return value;
  },
  downloadPause: (taskId) => invoke<void>("download_pause", { taskId }),
  downloadResume: (taskId) => invoke<void>("download_resume", { taskId }),
  downloadCancelPreparation: () => invoke<void>("download_cancel_preparation"),
  downloadCancel: (taskId) => invoke<void>("download_cancel", { taskId }),
  downloadRetry: (taskId) => invoke<void>("download_retry", { taskId }),
  downloadSetAssistantAllowed: (enabled) =>
    checked(() =>
      invoke<unknown>("download_set_assistant_allowed", { enabled }),
    ),
  downloadChooseFolder: () => invoke<void>("download_choose_folder"),
  downloadOpen: (taskId) => invoke<void>("download_open", { taskId }),
  downloadReveal: (taskId) => invoke<void>("download_reveal", { taskId }),
  snapshot: () => checked(() => invoke<unknown>("snapshot")),
  signIn: () => checked(() => invoke<unknown>("sign_in")),
  cancelSignIn: () => invoke<void>("cancel_sign_in"),
  signOut: () => checked(() => invoke<unknown>("sign_out")),
  launchAtLogin: () => invoke<LaunchState>("launch_at_login"),
  setLaunchAtLogin: (enabled) =>
    invoke<LaunchState>("set_launch_at_login", { enabled }),
  renameDevice: (deviceId, name) =>
    checked(() => invoke<unknown>("rename_device", { deviceId, name })),
  removeDevice: (deviceId) =>
    checked(() => invoke<unknown>("remove_device", { deviceId })),
  chooseReceiveFolder: () =>
    checked(() => invoke<unknown>("choose_receive_folder")),
  resetReceiveFolder: () =>
    checked(() => invoke<unknown>("reset_receive_folder")),
  revealReceived: (transferId) =>
    invoke<void>("reveal_received", { transferId }),
  startSend: () => checked(() => invoke<unknown>("start_send")),
  sendToDevice: (deviceId, draftId) =>
    ids(() => invoke<unknown>("send_to_device", { deviceId, draftId })),
  sendToDrive: (draftId) =>
    ids(() => invoke<unknown>("send_to_drive", { draftId })),
  driveRefresh: () => checked(() => invoke<unknown>("drive_refresh")),
  driveUpload: () => checked(() => invoke<unknown>("drive_upload")),
  driveDownload: (fileId) =>
    checked(() => invoke<unknown>("drive_download", { fileId })),
  drivePreviewAvailable: async (fileId, signal) => {
    if (signal.aborted)
      throw new BridgeError("CANCELLED", "preview check closed");
    const value = await invoke<unknown>("drive_preview_available", { fileId });
    if (signal.aborted)
      throw new BridgeError("CANCELLED", "preview check closed");
    if (typeof value !== "boolean")
      throw new BridgeError("INVALID_RESPONSE", "invalid preview availability");
    return value;
  },
  drivePreview: async (fileId, signal) => {
    const requestId = crypto.randomUUID();
    const close = () => {
      void invoke("drive_preview_close", { requestId }).catch(() => {});
    };
    if (signal.aborted) throw new BridgeError("CANCELLED", "preview closed");
    signal.addEventListener("abort", close, { once: true });
    try {
      const value = await invoke<unknown>("drive_preview_open", {
        fileId,
        requestId,
      });
      const v = value as {
        preview?: unknown;
        generation?: unknown;
        src?: unknown;
      } | null;
      if (
        !v ||
        !isFilePreview(v.preview) ||
        typeof v.generation !== "number" ||
        !Number.isSafeInteger(v.generation) ||
        v.generation < 1 ||
        (v.src !== null &&
          (typeof v.src !== "string" ||
            ![
              "http://assemble-preview.localhost",
              "assemble-preview://localhost",
            ].some(
              (origin) => v.src === `${origin}/${v.generation}/${fileId}`,
            )))
      )
        throw new BridgeError("INVALID_RESPONSE", "invalid preview response");
      if (signal.aborted) throw new BridgeError("CANCELLED", "preview closed");
      return {
        preview: v.preview,
        src: v.src as string | null,
        dispose: () => {
          signal.removeEventListener("abort", close);
          close();
        },
      };
    } catch (error) {
      signal.removeEventListener("abort", close);
      close();
      throw toBridgeError(error);
    }
  },
  driveRename: (fileId, name) =>
    checked(() => invoke<unknown>("drive_rename", { fileId, name })),
  driveDelete: (fileId) =>
    checked(() => invoke<unknown>("drive_delete", { fileId })),
  closeSendPanel: (ifIdle) =>
    invoke<void>("close_send_panel", ifIdle === undefined ? {} : { ifIdle }),
  openMain: () => invoke<void>("open_main"),
  openPublicMedia: () => invoke<void>("open_public_media"),
  openAboutLink: (target) => invoke<void>("open_about_link", { target }),
  openRecordLocation: (resource, id, label) =>
    invoke<void>("open_record_location", { resource, id, label }),
  cancelTransfer: (transferId) =>
    invoke<void>("cancel_transfer", { transferId }),
  retryTransfer: (transferId) => invoke<void>("retry_transfer", { transferId }),
  relocateTransfer: (transferId) =>
    invoke<void>("relocate_transfer", { transferId }),
  pauseTransfer: (transferId) => invoke<void>("pause_transfer", { transferId }),
  resumeTransfer: (transferId) =>
    invoke<void>("resume_transfer", { transferId }),
  setSendMenu: (enabled) =>
    checked(() => invoke<unknown>("set_send_menu", { enabled })),
  dismissNotice: () => checked(() => invoke<unknown>("dismiss_notice")),
  systemNotificationsRefresh: () =>
    checked(() => invoke<unknown>("system_notifications_refresh")),
  systemNotificationsRead: (items) =>
    checked(() => invoke<unknown>("system_notifications_read", { items })),
  plannerRefresh: () => checked(() => invoke<unknown>("planner_refresh")),
  plannerAgenda: (query) =>
    plannerRead(isPlannerAgendaPage, "planner_agenda", { query }),
  plannerContacts: () => plannerRead(isPlannerContacts, "planner_contacts"),
  plannerContactCreate: (name) =>
    plannerRead(isPlannerContact, "planner_contact_create", { name }),
  scheduleGet: (id) => plannerRead(isScheduleView, "schedule_get", { id }),
  scheduleParticipants: (id) =>
    plannerRead(isScheduleParticipants, "schedule_participants", { id }),
  setScheduleParticipants: (id, version, contactIds) =>
    plannerRead(isScheduleParticipants, "set_schedule_participants", {
      id,
      version,
      contactIds,
    }),
  scheduleCreate: (content) =>
    checked(() => invoke<unknown>("schedule_create", { content })),
  scheduleUpdate: (id, version, content) =>
    checked(() => invoke<unknown>("schedule_update", { id, version, content })),
  scheduleComplete: (id, version) =>
    checked(() => invoke<unknown>("schedule_complete", { id, version })),
  scheduleCancel: (id, version) =>
    checked(() => invoke<unknown>("schedule_cancel", { id, version })),
  scheduleReopen: (id, version) =>
    checked(() => invoke<unknown>("schedule_reopen", { id, version })),
  scheduleDelete: (id, version) =>
    checked(() => invoke<unknown>("schedule_delete", { id, version })),
  reminderCreate: (content) =>
    checked(() => invoke<unknown>("reminder_create", { content })),
  reminderUpdate: (id, version, content) =>
    checked(() => invoke<unknown>("reminder_update", { id, version, content })),
  reminderDismiss: (id, version) =>
    checked(() => invoke<unknown>("reminder_dismiss", { id, version })),
  reminderCancel: (id, version) =>
    checked(() => invoke<unknown>("reminder_cancel", { id, version })),
  reminderDelete: (id, version) =>
    checked(() => invoke<unknown>("reminder_delete", { id, version })),
  notificationsRead: (ids) =>
    checked(() => invoke<unknown>("notifications_read", { ids })),
  notificationsReadAll: () =>
    checked(() => invoke<unknown>("notifications_read_all")),
  plannerFocus: (notificationId) =>
    checked(() => invoke<unknown>("planner_focus", { notificationId })),
  plannerCompose: (kind) =>
    checked(() => invoke<unknown>("planner_compose", { compose: kind })),
  setPlannerMuted: (muted) =>
    checked(() => invoke<unknown>("set_planner_muted", { muted })),
  updateCheck: () => updateState(() => invoke<unknown>("update_check")),
  updateRestart: () => invoke<void>("update_restart"),
  subscribe: (listener, onError) =>
    listen<unknown>(SNAPSHOT_EVENT, (event) => {
      let next: Snapshot;
      try {
        next = requireSnapshot(event.payload);
      } catch (error) {
        onError?.(toBridgeError(error));
        return;
      }
      listener(next);
    }),
};

export const localSitesBridge: LocalSitesBridge = {
  list: () => mediaInvoke("local_sites_list", {}, isLocalSites),
  chooseAndStart: () =>
    mediaInvoke(
      "local_sites_choose",
      {},
      (value): value is import("./local-sites").LocalSite | null =>
        value === null || isLocalSite(value),
    ),
  stop: (id) => run(() => invoke<void>("local_sites_stop", { id })),
  open: (id) => run(() => invoke<void>("local_sites_open", { id })),
  copy: (id) => run(() => invoke<void>("local_sites_copy", { id })),
  subscribe: (changed) =>
    listen("assemble://local-sites-changed", () => changed()),
  subscribeFocus: async (changed) => {
    let active = true;
    let previous = 0n;
    const check = async () => {
      const revision = await mediaInvoke(
        "local_sites_focus_revision",
        {},
        (value): value is string =>
          typeof value === "string" &&
          /^(0|[1-9][0-9]{0,19})$/.test(value) &&
          BigInt(value) <= 18446744073709551615n,
      );
      if (active && BigInt(revision) > previous) {
        previous = BigInt(revision);
        changed();
      }
    };
    const stop = await listen("assemble://local-sites-focus", () => {
      void check().catch(() => {});
    });
    try {
      await check();
    } catch (error) {
      active = false;
      stop();
      throw error;
    }
    return () => {
      active = false;
      stop();
    };
  },
};

function requireDownloadPreview(value: unknown): DownloadPreview {
  if (!isDownloadPreview(value))
    throw new BridgeError("INVALID_RESPONSE", "invalid download preview");
  return value;
}

/** 取回一份状态，并在交界处核对它的形状。 */
async function checked(load: () => Promise<unknown>): Promise<Snapshot> {
  return requireSnapshot(await run(load));
}

async function plannerRead<T>(
  validate: (value: unknown) => value is T,
  command: string,
  args?: Record<string, unknown>,
): Promise<T> {
  const value = await run(() => invoke<unknown>(command, args));
  if (!validate(value))
    throw new BridgeError("INVALID_RESPONSE", "invalid planner response");
  return value;
}

/** 取回自动更新的状态，并在交界处核对它的形状。 */
async function updateState(load: () => Promise<unknown>): Promise<UpdateView> {
  const value = await run(load);
  if (!isUpdateView(value))
    throw new BridgeError("INVALID_RESPONSE", "invalid update state");
  return value;
}

/** 取回一组标识，并在交界处核对它的形状。 */
async function ids(load: () => Promise<unknown>): Promise<string[]> {
  const value = await run(load);
  if (
    Array.isArray(value) &&
    value.every((id) => typeof id === "string" && id.length > 0)
  ) {
    return value as string[];
  }
  throw new BridgeError(
    "INVALID_STATE",
    "the identifiers sent by the desktop shell have an unknown shape",
  );
}

function requireSnapshot(value: unknown): Snapshot {
  if (isSnapshot(value)) return value;
  throw new BridgeError(
    "DESKTOP_STATE_INVALID",
    "the state sent by the desktop shell has an unknown shape",
  );
}

/** 把 Rust 侧拒绝命令时的任意值收敛成 `BridgeError`。 */
export function toBridgeError(error: unknown): BridgeError {
  if (error instanceof BridgeError) return error;
  if (typeof error === "object" && error !== null && "code" in error) {
    const { code, message } = error as { code: unknown; message: unknown };
    if (typeof code === "string") {
      return new BridgeError(code, typeof message === "string" ? message : "");
    }
  }
  return new BridgeError("UNKNOWN", typeof error === "string" ? error : "");
}

/** 执行一条命令，并把任何失败收敛成 `BridgeError`。 */
export async function run<T>(operation: () => Promise<T>): Promise<T> {
  try {
    return await operation();
  } catch (error) {
    throw toBridgeError(error);
  }
}

export interface MediaBridge {
  client(scope: MediaScope): MediaClient;
  image: ImageLoader;
  copyMagnet(scope: MediaScope, id: string): Promise<void>;
}

/** 复制只传标识，Rust 重新核验账户并读取原文后写系统剪贴板。 */
export const memoBridge: MemoBridge = {
  openLocation: (id, label) =>
    run(() =>
      invoke<void>("open_record_location", { resource: "memo", id, label }),
    ),
  list: (query, signal) =>
    mediaInvoke("memo_list", { query }, isMemoList, signal),
  get: (id, signal) => mediaInvoke("memo_get", { id }, isMemo, signal),
  create: (content, requestId, signal) =>
    mediaInvoke(
      "memo_create",
      { input: { content, requestId } },
      isMemo,
      signal,
    ),
  update: (id, version, content, signal) =>
    mediaInvoke(
      "memo_update",
      { id, input: { version, content } },
      isMemo,
      signal,
    ),
  remove: async (id, version, signal) => {
    signal?.throwIfAborted();
    await run(() => invoke<void>("memo_remove", { id, version }));
    signal?.throwIfAborted();
  },
  copy: async (id, signal) => {
    signal?.throwIfAborted();
    await run(() => invoke<void>("memo_copy", { id }));
    signal?.throwIfAborted();
  },
};

export function sharedTextBridge(deviceId: string): SharedTextBridge {
  return {
    get: () => mediaInvoke("shared_text_get", { deviceId }, isSharedText),
    put: (input) =>
      mediaInvoke("shared_text_put", { deviceId, input }, isSharedText),
  };
}

export const remoteBridge: RemoteBridge = {
  audio: (id, after) =>
    mediaInvoke("remote_audio", { id, after }, isAudioPlayback),
  clipboard: (id, direction, paste) =>
    mediaInvoke(
      "remote_clipboard",
      { id, direction, paste },
      isClipboardStatus,
    ),
  request: (hostId) =>
    mediaInvoke("remote_request", { hostId }, isRemoteSession),
  approve: (id) => mediaInvoke("remote_approve", { id }, isRemoteSession),
  end: (id) => run(() => invoke<void>("remote_end", { id })),
  poll: (id, frameAfter) =>
    mediaInvoke("remote_poll", { id, frameAfter }, isRemotePoll),
  inputs: (id, events) =>
    run(() => invoke<void>("remote_inputs", { id, events })),
  fullscreen: (enabled) =>
    run(() => invoke<void>("remote_fullscreen", { enabled })),
};

async function mediaInvoke<T>(
  command: string,
  args: Record<string, unknown>,
  guard: (value: unknown) => value is T,
  signal?: AbortSignal,
): Promise<T> {
  signal?.throwIfAborted();
  const value = await run(() => invoke<unknown>(command, args));
  signal?.throwIfAborted();
  if (!guard(value))
    throw new BridgeError(
      "INVALID_STATE",
      "the command response has an unknown shape",
    );
  return value;
}
async function trashRead<T>(
  command: string,
  args: Record<string, unknown>,
  guard: (value: unknown) => value is T,
  signal?: AbortSignal,
): Promise<T> {
  signal?.throwIfAborted();
  const requestId = crypto.randomUUID();
  const close = () => {
    void invoke("drive_trash_cancel", { requestId }).catch(() => {});
  };
  signal?.addEventListener("abort", close, { once: true });
  try {
    return await mediaInvoke(command, { ...args, requestId }, guard, signal);
  } finally {
    signal?.removeEventListener("abort", close);
    close();
  }
}
/** 影视同样只走具名命令；界面既不能指定网络地址，也拿不到本机图片路径。 */
export const mediaBridge: MediaBridge = {
  client: (scope) => ({
    scope,
    capabilities: (signal) =>
      mediaInvoke("media_capabilities", {}, isMediaCapabilities, signal),
    list: (query = {}, signal) =>
      mediaInvoke("media_list", { scope, query }, isMediaList, signal),
    cachedList: (query, signal) =>
      mediaInvoke(
        "media_cached_list",
        { scope, query },
        (value): value is import("@assemble/media").MediaList | null =>
          value === null || isMediaList(value),
        signal,
      ),
    get: (id, signal) =>
      mediaInvoke("media_get", { scope, id }, isMediaEntry, signal),
    create: (content, requestId, signal) => {
      return mediaInvoke(
        "media_create",
        { input: { content, requestId } },
        isMediaEntry,
        signal,
      );
    },
    update: (id, version, content, signal) => {
      return mediaInvoke(
        "media_update",
        { id, input: { version, content } },
        isMediaEntry,
        signal,
      );
    },
    remove: async (id, version, signal) => {
      signal?.throwIfAborted();
      await run(() => invoke<void>("media_remove", { id, version }));
      signal?.throwIfAborted();
    },
    search: (provider, mediaType, q, signal) =>
      mediaInvoke(
        "media_search",
        { provider, mediaType, q },
        (value): value is import("@assemble/media").MediaCandidate[] =>
          Array.isArray(value) && value.every(isMediaCandidate),
        signal,
      ),
    catalog: (identity, signal) =>
      mediaInvoke("media_catalog", { identity }, isMediaCandidate, signal),
    actor: (identity, mediaType, query = {}, signal) =>
      mediaInvoke(
        "media_actor",
        {
          identity,
          mediaType,
          page: query.page ?? 1,
          pageSize: query.pageSize ?? 24,
        },
        isMediaActorCredits,
        signal,
      ),
    import: (identity, requestId, signal) => {
      return mediaInvoke(
        "media_import",
        { input: { identity, requestId } },
        isMediaJob,
        signal,
      );
    },
    job: (id, signal) => {
      return mediaInvoke("media_job", { id }, isMediaJob, signal);
    },
    gallery: (id, signal) =>
      mediaInvoke("media_gallery", { scope, id }, isMediaGallery, signal),
    syncGallery: (id, version, requestId, signal) => {
      return mediaInvoke(
        "media_sync_gallery",
        { id, input: { version, requestId } },
        isMediaJob,
        signal,
      );
    },
    selectPoster: (id, version, assetId, signal) => {
      return mediaInvoke(
        "media_select_poster",
        { id, input: { version, assetId } },
        isMediaEntry,
        signal,
      );
    },
  }),
  image: (image, variant, signal) =>
    mediaInvoke(
      "media_image",
      { assetId: image.assetId, variant },
      (value): value is string =>
        typeof value === "string" &&
        /^data:image\/(?:jpeg|png|webp);base64,[A-Za-z0-9+/]+={0,2}$/.test(
          value,
        ),
      signal,
    ),
  copyMagnet: (scope, id) =>
    run(() => invoke<void>("media_copy_magnet", { scope, id })),
};
