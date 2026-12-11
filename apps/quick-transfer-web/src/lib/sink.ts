import { QuickError } from "./api";
import { MEMORY_LIMIT, type Offer, safeName } from "./protocol";

export interface Sink {
  write(bytes: Uint8Array<ArrayBuffer>): Promise<void>;
  finish(): Promise<string | null>;
  abort(): Promise<void>;
}
export interface Target {
  open(): Promise<Sink>;
}
interface SaveWindow extends Window {
  showSaveFilePicker?: (options: {
    suggestedName: string;
  }) => Promise<FileSystemFileHandle>;
}

async function ensureEmpty(handle: FileSystemFileHandle) {
  let file: File;
  try {
    file = await handle.getFile();
  } catch {
    throw new QuickError("QUICK_SAVE_FAILED");
  }
  if (file.size !== 0) throw new QuickError("QUICK_TARGET_EXISTS");
}

/** 必须直接由接收按钮调用，文件选择器需要保留这次点击的用户激活。 */
export async function chooseTarget(offer: Offer): Promise<Target> {
  const picker = (window as SaveWindow).showSaveFilePicker;
  if (typeof picker === "function") {
    let handle: FileSystemFileHandle;
    try {
      handle = await picker.call(window, {
        suggestedName: safeName(offer.name),
      });
    } catch (error) {
      if (error instanceof DOMException && error.name === "AbortError")
        throw new QuickError("QUICK_CANCELLED");
      throw new QuickError("QUICK_SAVE_FAILED");
    }
    // 浏览器的保存选择器允许选中已有文件，不能把这种选择变成自动覆盖。
    await ensureEmpty(handle);
    return {
      open: async () => {
        let stream: FileSystemWritableFileStream;
        try {
          await ensureEmpty(handle);
          stream = await handle.createWritable({ keepExistingData: false });
        } catch (error) {
          if (error instanceof QuickError) throw error;
          throw new QuickError("QUICK_SAVE_FAILED");
        }
        return {
          write: async (bytes) => {
            try {
              await stream.write(bytes);
            } catch {
              throw new QuickError("QUICK_SAVE_FAILED");
            }
          },
          finish: async () => {
            try {
              await stream.close();
              return null;
            } catch {
              throw new QuickError("QUICK_SAVE_FAILED");
            }
          },
          abort: async () => {
            try {
              await stream.abort();
            } catch {
              /* 已关闭的临时写入无需再次撤销。 */
            }
          },
        };
      },
    };
  }
  if (offer.size > MEMORY_LIMIT) throw new QuickError("QUICK_MEMORY_LIMIT");
  return {
    open: async () => {
      let parts: Uint8Array<ArrayBuffer>[] = [];
      let length = 0;
      return {
        write: async (bytes) => {
          length += bytes.length;
          if (length > MEMORY_LIMIT || length > offer.size)
            throw new QuickError("QUICK_MEMORY_LIMIT");
          parts.push(bytes);
        },
        finish: async () => {
          const url = URL.createObjectURL(
            new Blob(parts, { type: "application/octet-stream" }),
          );
          parts = [];
          return url;
        },
        abort: async () => {
          parts = [];
        },
      };
    },
  };
}
