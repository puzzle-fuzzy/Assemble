// 修订号属于整个原生进程，跨登录保持递增；每个消费者独立记住已见的最大值。
import type { Snapshot } from "./types";

const MAX_REVISION = "18446744073709551615";

export function isSnapshotRevision(value: unknown): value is string {
  return (
    typeof value === "string" &&
    // 精确比对整个匹配，避免 `$` 在末尾换行之前也算结束。
    /^(?:0|[1-9]\d{0,19})/.exec(value)?.[0] === value &&
    (value.length < MAX_REVISION.length || value <= MAX_REVISION)
  );
}

export class SnapshotOrder {
  private revision: bigint | null = null;

  accept(snapshot: Pick<Snapshot, "snapshotRevision">): boolean {
    if (!isSnapshotRevision(snapshot.snapshotRevision)) return false;
    const revision = BigInt(snapshot.snapshotRevision);
    if (this.revision !== null && revision <= this.revision) return false;
    this.revision = revision;
    return true;
  }
}
