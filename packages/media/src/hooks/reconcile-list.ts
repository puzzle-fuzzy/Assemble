import type { MediaEntry } from "../model";

/** 未变化的条目保留引用，避免每次后台对账都重新读取封面和重置行内控件。 */
export function reconcileMediaEntries(
  previous: readonly MediaEntry[],
  incoming: readonly MediaEntry[],
) {
  const known = new Map(previous.map((entry) => [entry.id, entry]));
  return incoming.map((entry) => {
    const current = known.get(entry.id);
    return current?.version === entry.version &&
      current.updatedAt === entry.updatedAt
      ? current
      : entry;
  });
}
