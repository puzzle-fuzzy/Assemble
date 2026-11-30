import { AdminRequestError, request } from "./api";

// 与 assemble-protocol 的站点发布契约同形，只接受受控标识和明确的发布动作。
export interface Site {
  id: string;
  slug: string;
  revision: number;
  liveVersionId: string | null;
  liveUrl: string | null;
}

export interface SiteVersion {
  id: string;
  createdAt: string;
  size: number;
  fileCount: number;
  spa: boolean;
  previewUrl: string;
  wasPublished?: boolean;
  inspection?: SiteInspection | null;
}

export interface SiteInspection {
  rootRelative: number;
  missing: number;
  serviceWorker: boolean;
  skipped: boolean;
}

export interface SitesList {
  sites: Site[];
  configured: boolean;
}

export interface SiteVersionsList {
  versions: SiteVersion[];
}

export const sitesPath = "/v1/admin/sites";
export const siteSlugPattern = "[a-z0-9](?:[a-z0-9\\-]{0,61}[a-z0-9])?";
const slug = new RegExp(`^${siteSlugPattern}$`, "u");
const safeId = /^[a-zA-Z0-9_-]{1,200}$/;
const object = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null;
const count = (value: unknown): value is number =>
  typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
const id = (value: unknown): value is string =>
  typeof value === "string" && safeId.test(value);

function isSite(value: unknown): value is Site {
  return (
    object(value) &&
    id(value.id) &&
    typeof value.slug === "string" &&
    slug.test(value.slug) &&
    count(value.revision) &&
    (value.liveVersionId === null || id(value.liveVersionId)) &&
    (value.liveUrl === null || typeof value.liveUrl === "string")
  );
}

function isVersion(value: unknown): value is SiteVersion {
  return (
    object(value) &&
    id(value.id) &&
    typeof value.createdAt === "string" &&
    Number.isFinite(Date.parse(value.createdAt)) &&
    count(value.size) &&
    count(value.fileCount) &&
    typeof value.spa === "boolean" &&
    typeof value.previewUrl === "string" &&
    (value.wasPublished === undefined ||
      typeof value.wasPublished === "boolean") &&
    (value.inspection == null || isInspection(value.inspection))
  );
}

function isInspection(value: unknown): value is SiteInspection {
  return (
    object(value) &&
    count(value.rootRelative) &&
    count(value.missing) &&
    typeof value.serviceWorker === "boolean" &&
    typeof value.skipped === "boolean"
  );
}

function invalidResponse(): never {
  throw new AdminRequestError("unavailable");
}

export function decodeSites(value: unknown): SitesList {
  if (
    !object(value) ||
    typeof value.configured !== "boolean" ||
    !Array.isArray(value.sites) ||
    !value.sites.every(isSite)
  ) {
    return invalidResponse();
  }
  return { configured: value.configured, sites: value.sites };
}

export function decodeVersions(value: unknown): SiteVersionsList {
  if (
    !object(value) ||
    !Array.isArray(value.versions) ||
    !value.versions.every(isVersion)
  ) {
    return invalidResponse();
  }
  return { versions: value.versions };
}

const sitePath = (siteId: string) =>
  `${sitesPath}/${encodeURIComponent(siteId)}`;
export const versionsPath = (siteId: string) => `${sitePath(siteId)}/versions`;

export async function createSite(
  value: string,
  csrfToken: string,
  signal: AbortSignal,
): Promise<Site> {
  const result: unknown = await request(sitesPath, signal, {
    csrfToken,
    body: { slug: value },
  });
  return isSite(result) && result.slug === value ? result : invalidResponse();
}

export async function uploadSiteVersion(
  siteId: string,
  file: File,
  spa: boolean,
  csrfToken: string,
  signal: AbortSignal,
): Promise<SiteVersion> {
  const result: unknown = await request(
    `${versionsPath(siteId)}?spa=${spa}`,
    signal,
    {
      csrfToken,
      file,
    },
  );
  return isVersion(result) && result.spa === spa ? result : invalidResponse();
}

export async function setSitePublication(
  site: Site,
  versionId: string | null,
  csrfToken: string,
  signal: AbortSignal,
): Promise<Site> {
  const result: unknown = await request(
    `${sitePath(site.id)}/publication`,
    signal,
    {
      csrfToken,
      method: versionId === null ? "DELETE" : "PUT",
      body: {
        revision: site.revision,
        ...(versionId === null ? {} : { versionId }),
      },
    },
  );
  return isSite(result) &&
    result.id === site.id &&
    result.liveVersionId === versionId
    ? result
    : invalidResponse();
}

export async function removeSiteVersion(
  siteId: string,
  versionId: string,
  csrfToken: string,
  signal: AbortSignal,
): Promise<void> {
  await request<void>(
    `${versionsPath(siteId)}/${encodeURIComponent(versionId)}`,
    signal,
    {
      csrfToken,
      method: "DELETE",
    },
  );
}

/** Cookie 不按端口隔离，站点链接必须去不同主机。 */
export function isolatedSiteLink(raw: string | null): string | null {
  if (!raw) return null;
  try {
    const link = new URL(raw);
    const app = window.location;
    if (link.username || link.password || link.hostname === app.hostname)
      return null;
    const loopback = (host: string) =>
      host === "127.0.0.1" || host === "localhost" || host === "[::1]";
    if (loopback(app.hostname) && loopback(link.hostname)) {
      return link.protocol === "https:" || link.protocol === "http:"
        ? link.href
        : null;
    }
    return link.protocol === "https:" ? link.href : null;
  } catch {
    return null;
  }
}
