import { Alert, AlertDescription } from "@assemble/ui/alert";
import { Button } from "@assemble/ui/button";
import { Empty, EmptyHeader, EmptyTitle } from "@assemble/ui/empty";
import { ExternalLinkIcon } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import {
  type AccessFailure,
  AdminRequestError,
  type AdminSession,
} from "../lib/api";
import { useAdminTranslation } from "../lib/i18n";
import { isolatedSiteLink } from "../lib/sites-api";
import { useSitesTranslation } from "../lib/sites-i18n";

export interface SiteAccess {
  session: AdminSession;
  onAccessFailure: (failure: AccessFailure) => void;
}

const siteCodes = new Set([
  "SITE_DISABLED",
  "SITE_BUSY",
  "SITE_SLUG_TAKEN",
  "SITE_INVALID_SLUG",
  "SITE_INVALID_ARCHIVE",
  "SITE_VERSION_LIVE",
  "STORAGE_FULL",
  "VERSION_CONFLICT",
]);

export function useSiteMutation(
  onAccessFailure: SiteAccess["onAccessFailure"],
) {
  const active = useRef<AbortController | null>(null);
  const [pending, setPending] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  useEffect(() => () => active.current?.abort(), []);

  async function run<T>(
    operation: (signal: AbortSignal) => Promise<T>,
    onSuccess: (value: T) => void,
  ) {
    if (active.current) return;
    const controller = new AbortController();
    active.current = controller;
    setPending(true);
    setFailure(null);
    try {
      const result = await operation(controller.signal);
      if (!controller.signal.aborted) onSuccess(result);
    } catch (error: unknown) {
      if (controller.signal.aborted) return;
      const kind =
        error instanceof AdminRequestError ? error.kind : "unavailable";
      if (kind === "signedOut" || kind === "forbidden") {
        onAccessFailure(kind);
      } else {
        const code =
          error instanceof AdminRequestError ? error.code : undefined;
        setFailure(code && siteCodes.has(code) ? code : kind);
      }
    } finally {
      if (active.current === controller) active.current = null;
      if (!controller.signal.aborted) setPending(false);
    }
  }

  return { pending, failure, clearFailure: () => setFailure(null), run };
}

export function SiteFailure({ failure }: { failure: string }) {
  const { t } = useSitesTranslation();
  return (
    <Alert variant="destructive">
      <AlertDescription>
        {t(`error.${failure}`, { defaultValue: t("error.unavailable") })}
      </AlertDescription>
    </Alert>
  );
}

export function SiteLoadFailure({ retry }: { retry: () => void }) {
  const { t } = useSitesTranslation();
  const { t: admin } = useAdminTranslation();
  return (
    <Alert variant="destructive">
      <AlertDescription className="flex flex-wrap items-center gap-2">
        {t("loadFailed")}
        <Button variant="outline" onClick={retry}>
          {admin("common.retry")}
        </Button>
      </AlertDescription>
    </Alert>
  );
}

export function EmptyMessage({ children }: { children: string }) {
  return (
    <Empty>
      <EmptyHeader>
        <EmptyTitle>{children}</EmptyTitle>
      </EmptyHeader>
    </Empty>
  );
}

export function SiteLink({
  url,
  label,
}: {
  url: string | null;
  label: string;
}) {
  const href = isolatedSiteLink(url);
  if (!href) return null;
  return (
    <Button asChild variant="outline" size="sm">
      <a href={href} target="_blank" rel="noopener noreferrer">
        {label}
        <ExternalLinkIcon data-icon="inline-end" aria-hidden="true" />
      </a>
    </Button>
  );
}
