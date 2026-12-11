/** 与 assemble-protocol::content 对照；通知只触发重新读取，不直接覆盖业务资料。 */
export const contentResources = [
  "drive",
  "memos",
  "media",
  "mediaJobs",
  "sharedText",
  "planner",
  "life",
  "systemNotifications",
  "sites",
  "admin",
  "devices",
  "session",
] as const;
export type ContentResource = (typeof contentResources)[number];
export type ContentRevisions = Partial<Record<ContentResource, string>>;

export function isContentResource(value: unknown): value is ContentResource {
  return (
    typeof value === "string" &&
    contentResources.some((resource) => resource === value)
  );
}

export function isContentRevisions(value: unknown): value is ContentRevisions {
  return (
    typeof value === "object" &&
    value !== null &&
    !Array.isArray(value) &&
    Object.entries(value).every(
      ([resource, revision]) =>
        isContentResource(resource) &&
        typeof revision === "string" &&
        /^(0|[1-9][0-9]{0,19})$/.test(revision) &&
        BigInt(revision) <= 18446744073709551615n,
    )
  );
}

const listeners = new Set<(resource: ContentResource) => void>();
export function invalidateContent(resources: readonly ContentResource[]) {
  for (const resource of new Set(resources))
    for (const listener of [...listeners]) listener(resource);
}
export function subscribeContent(
  resources: readonly ContentResource[],
  listener: () => void,
) {
  const receive = (resource: ContentResource) => {
    if (resources.includes(resource)) listener();
  };
  listeners.add(receive);
  return () => {
    listeners.delete(receive);
  };
}

export class ContentRevisionObserver {
  private identity: string | null = null;
  private revisions: ContentRevisions = {};
  apply(identity: string | null, revisions: ContentRevisions) {
    const changed =
      this.identity === identity && identity !== null
        ? contentResources.filter(
            (resource) =>
              revisions[resource] !== undefined &&
              revisions[resource] !== this.revisions[resource],
          )
        : [];
    this.identity = identity;
    this.revisions = { ...revisions };
    invalidateContent(changed);
  }
}
