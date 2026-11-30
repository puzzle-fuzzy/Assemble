import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@assemble/ui/alert-dialog";
import { Badge } from "@assemble/ui/badge";
import { Button } from "@assemble/ui/button";
import { Checkbox } from "@assemble/ui/checkbox";
import { DataTable, type DataTableColumn } from "@assemble/ui/data-table";
import { Field, FieldDescription, FieldLabel } from "@assemble/ui/field";
import { Input } from "@assemble/ui/input";
import { useId, useRef, useState } from "react";
import { useAdminTranslation } from "../lib/i18n";
import {
  decodeVersions,
  removeSiteVersion,
  type Site,
  type SiteInspection,
  type SiteVersion,
  setSitePublication,
  uploadSiteVersion,
  versionsPath,
} from "../lib/sites-api";
import { useSitesTranslation } from "../lib/sites-i18n";
import { RecordedTime } from "../lib/text";
import { useResource } from "../lib/use-resource";
import { DetailDialog } from "./detail-dialog";
import { LoadingContent } from "./feedback";
import {
  EmptyMessage,
  type SiteAccess,
  SiteFailure,
  SiteLink,
  SiteLoadFailure,
  useSiteMutation,
} from "./site-controls";
import { storageBytes } from "./storage-overview";

function InspectionWarnings({
  inspection,
}: {
  inspection?: SiteInspection | null;
}) {
  const { t } = useSitesTranslation();
  if (!inspection) return null;
  const { rootRelative, missing, serviceWorker, skipped } = inspection;
  if (!(rootRelative || missing || serviceWorker || skipped)) return null;
  return (
    <ul
      aria-label={t("inspection.label")}
      className="flex flex-col gap-1 whitespace-normal text-xs text-warning"
    >
      {rootRelative > 0 && (
        <li>{t("inspection.rootRelative", { count: rootRelative })}</li>
      )}
      {missing > 0 && <li>{t("inspection.missing", { count: missing })}</li>}
      {serviceWorker && <li>{t("inspection.serviceWorker")}</li>}
      {skipped && <li>{t("inspection.skipped")}</li>}
    </ul>
  );
}

function SiteVersionUpload({
  siteId,
  session,
  mutation: { pending, failure, clearFailure, run },
  onUploaded,
}: {
  siteId: string;
  session: SiteAccess["session"];
  mutation: ReturnType<typeof useSiteMutation>;
  onUploaded: (version: SiteVersion) => void;
}) {
  const { t } = useSitesTranslation();
  const key = useId();
  const fileInput = useRef<HTMLInputElement | null>(null);
  const [file, setFile] = useState<File | null>(null);
  const [spa, setSpa] = useState(false);
  return (
    <form
      className="flex flex-col gap-4"
      onSubmit={(event) => {
        event.preventDefault();
        if (!file) return;
        void run(
          (signal) =>
            uploadSiteVersion(siteId, file, spa, session.csrfToken, signal),
          (version) => {
            if (fileInput.current) fileInput.current.value = "";
            setFile(null);
            onUploaded(version);
          },
        );
      }}
    >
      <Field>
        <FieldLabel htmlFor={`${key}-zip`}>{t("zip")}</FieldLabel>
        <Input
          ref={fileInput}
          id={`${key}-zip`}
          type="file"
          accept=".zip,application/zip"
          required
          aria-describedby={`${key}-zip-hint`}
          disabled={pending}
          onChange={(event) => {
            setFile(event.currentTarget.files?.item(0) ?? null);
            clearFailure();
          }}
        />
        <FieldDescription id={`${key}-zip-hint`}>
          {t("zipHint")}
        </FieldDescription>
      </Field>
      <Field orientation="horizontal">
        <Checkbox
          id={`${key}-spa`}
          aria-describedby={`${key}-spa-hint`}
          disabled={pending}
          checked={spa}
          onCheckedChange={(value) => setSpa(value === true)}
        />
        <div className="min-w-0">
          <FieldLabel htmlFor={`${key}-spa`}>{t("spa")}</FieldLabel>
          <FieldDescription id={`${key}-spa-hint`}>
            {t("spaHint")}
          </FieldDescription>
        </div>
      </Field>
      {failure && <SiteFailure failure={failure} />}
      <Button type="submit" className="self-start" disabled={pending || !file}>
        {t(pending ? "uploading" : "upload")}
      </Button>
      {pending && (
        <span role="status" className="sr-only">
          {t("uploading")}
        </span>
      )}
    </form>
  );
}

type VersionAction =
  | { kind: "publish" | "rollback" | "removeVersion"; version: SiteVersion }
  | { kind: "unpublish" };

function VersionActionDialog({
  action,
  site,
  session,
  onAccessFailure,
  onClose,
  onUpdate,
  onRemove,
  onReload,
  returnFocus,
}: SiteAccess & {
  action: VersionAction;
  site: Site;
  onClose: () => void;
  onUpdate: (updated: Site) => void;
  onRemove: (version: SiteVersion) => void;
  onReload: () => void;
  returnFocus: HTMLElement | null;
}) {
  const { t } = useSitesTranslation();
  const { pending, failure, run } = useSiteMutation(onAccessFailure);
  const version = "version" in action ? action.version.id.slice(0, 12) : "";
  const title = {
    publish: "confirmPublish",
    rollback: "confirmRollback",
    unpublish: "confirmUnpublish",
    removeVersion: "confirmRemove",
  }[action.kind];
  const description = {
    publish: "confirmSwitchDescription",
    rollback: "confirmSwitchDescription",
    unpublish: "confirmUnpublishDescription",
    removeVersion: "confirmRemoveDescription",
  }[action.kind];
  const needsReload =
    failure === "VERSION_CONFLICT" ||
    failure === "SITE_VERSION_LIVE" ||
    failure === "notFound" ||
    failure === "unavailable";
  return (
    <AlertDialog open onOpenChange={(value) => !value && !pending && onClose()}>
      <AlertDialogContent
        onEscapeKeyDown={(event) => pending && event.preventDefault()}
        onCloseAutoFocus={(event) => {
          if (returnFocus?.isConnected) {
            event.preventDefault();
            returnFocus.focus();
          }
        }}
      >
        <AlertDialogHeader>
          <AlertDialogTitle>
            {t(title, { slug: site.slug, version })}
          </AlertDialogTitle>
          <AlertDialogDescription>{t(description)}</AlertDialogDescription>
        </AlertDialogHeader>
        {failure && <SiteFailure failure={failure} />}
        <AlertDialogFooter>
          <AlertDialogCancel disabled={pending}>
            {t("cancel")}
          </AlertDialogCancel>
          <AlertDialogAction
            disabled={pending}
            variant={
              action.kind === "removeVersion" ? "destructive" : "default"
            }
            onClick={(event) => {
              event.preventDefault();
              if (needsReload) {
                onReload();
                return;
              }
              if (action.kind === "removeVersion") {
                void run(
                  (signal) =>
                    removeSiteVersion(
                      site.id,
                      action.version.id,
                      session.csrfToken,
                      signal,
                    ),
                  () => onRemove(action.version),
                );
              } else {
                void run(
                  (signal) =>
                    setSitePublication(
                      site,
                      action.kind === "unpublish" ? null : action.version.id,
                      session.csrfToken,
                      signal,
                    ),
                  onUpdate,
                );
              }
            }}
          >
            {t(pending ? "applying" : needsReload ? "refresh" : action.kind)}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}

export function SiteVersionsDialog({
  site,
  access,
  configured,
  onClose,
  onSiteUpdated,
  onReload,
}: {
  site: Site;
  access: SiteAccess;
  configured: boolean;
  onClose: () => void;
  onSiteUpdated: (site: Site) => void;
  onReload: () => void;
}) {
  const { t, i18n } = useSitesTranslation();
  const { t: admin } = useAdminTranslation();
  const language = i18n.resolvedLanguage || i18n.language;
  const { resource, update } = useResource(
    versionsPath(site.id),
    access.onAccessFailure,
    decodeVersions,
  );
  const upload = useSiteMutation(access.onAccessFailure);
  const [selection, setSelection] = useState<VersionAction | null>(null);
  const returnFocus = useRef<HTMLElement | null>(null);
  const [notice, setNotice] = useState<
    | { kind: "uploaded"; inspection: SiteVersion["inspection"] }
    | { kind: "publicationUpdated" | "publicationCleared" | "versionRemoved" }
    | null
  >(null);
  function select(action: VersionAction, trigger: HTMLElement) {
    returnFocus.current = trigger;
    setNotice(null);
    setSelection(action);
  }
  const columns: DataTableColumn<SiteVersion>[] = [
    {
      id: "version",
      label: t("version"),
      cell: (version) => (
        <div className="flex flex-col gap-1">
          <code className="text-xs" title={version.id}>
            {version.id.slice(0, 12)}
          </code>
          <InspectionWarnings inspection={version.inspection} />
        </div>
      ),
    },
    {
      id: "createdAt",
      label: t("createdAt"),
      cell: (version) => <RecordedTime value={version.createdAt} />,
    },
    {
      id: "files",
      label: t("files"),
      cell: (version) => version.fileCount.toLocaleString(language),
    },
    {
      id: "size",
      label: t("size"),
      cell: (version) => storageBytes(version.size, language),
    },
    {
      id: "routing",
      label: t("routing"),
      cell: (version) => t(version.spa ? "spa" : "static"),
    },
    {
      id: "status",
      label: t("status"),
      cell: (version) =>
        version.id === site.liveVersionId ? (
          <Badge>{t("live")}</Badge>
        ) : (
          t("unpublished")
        ),
    },
    {
      id: "actions",
      label: admin("common.actions"),
      hideable: false,
      cell: (version) => {
        const live = version.id === site.liveVersionId;
        const kind = version.wasPublished ? "rollback" : "publish";
        return (
          <div className="flex flex-wrap items-center gap-2">
            <SiteLink
              url={configured ? version.previewUrl : null}
              label={t("preview")}
            />
            {configured && !live && (
              <Button
                variant="outline"
                size="sm"
                disabled={upload.pending}
                onClick={(event) =>
                  select({ kind, version }, event.currentTarget)
                }
              >
                {t(kind)}
              </Button>
            )}
            {!live && (
              <Button
                variant="ghost"
                size="sm"
                disabled={upload.pending}
                onClick={(event) =>
                  select(
                    { kind: "removeVersion", version },
                    event.currentTarget,
                  )
                }
              >
                {t("removeVersion")}
              </Button>
            )}
          </div>
        );
      },
    },
  ];
  return (
    <DetailDialog
      title={t("versions", { slug: site.slug })}
      onClose={onClose}
      dismissible={!upload.pending}
    >
      {site.liveVersionId && (
        <div className="flex flex-wrap items-center gap-2">
          <SiteLink
            url={configured ? site.liveUrl : null}
            label={t("viewLive")}
          />
          <Button
            variant="outline"
            size="sm"
            disabled={upload.pending}
            onClick={(event) =>
              select({ kind: "unpublish" }, event.currentTarget)
            }
          >
            {t("unpublish")}
          </Button>
        </div>
      )}
      {configured && resource.phase === "ready" && (
        <SiteVersionUpload
          key={site.id}
          siteId={site.id}
          session={access.session}
          mutation={upload}
          onUploaded={(version) => {
            update((previous) => ({
              versions: [
                version,
                ...previous.versions.filter((item) => item.id !== version.id),
              ],
            }));
            setNotice({ kind: "uploaded", inspection: version.inspection });
          }}
        />
      )}
      {notice && (
        <div
          role="status"
          className="flex flex-col gap-1 text-sm text-muted-foreground"
        >
          <p>{t(notice.kind)}</p>
          {notice.kind === "uploaded" && (
            <InspectionWarnings inspection={notice.inspection} />
          )}
        </div>
      )}
      {resource.phase === "loading" && <LoadingContent />}
      {resource.phase === "error" && <SiteLoadFailure retry={onReload} />}
      {resource.phase === "ready" && (
        <DataTable
          variant="management"
          defaultPageSize={20}
          label={t("history")}
          columns={columns}
          data={resource.value.versions}
          getRowLabel={(version) => version.id}
          selectable={false}
          reorderable={false}
          emptyState={<EmptyMessage>{t("noVersions")}</EmptyMessage>}
          actions={
            <Button
              size="sm"
              variant="outline"
              disabled={upload.pending}
              onClick={onReload}
            >
              {t("refresh")}
            </Button>
          }
        />
      )}
      {selection && (
        <VersionActionDialog
          {...access}
          action={selection}
          site={site}
          returnFocus={returnFocus.current}
          onClose={() => setSelection(null)}
          onReload={() => {
            setSelection(null);
            onReload();
          }}
          onUpdate={(updated) => {
            onSiteUpdated(updated);
            if (updated.liveVersionId) {
              update((previous) => ({
                versions: previous.versions.map((version) =>
                  version.id === updated.liveVersionId
                    ? { ...version, wasPublished: true }
                    : version,
                ),
              }));
            }
            setNotice({
              kind: updated.liveVersionId
                ? "publicationUpdated"
                : "publicationCleared",
            });
            setSelection(null);
          }}
          onRemove={(version) => {
            update((previous) => ({
              versions: previous.versions.filter(
                (item) => item.id !== version.id,
              ),
            }));
            setNotice({ kind: "versionRemoved" });
            setSelection(null);
          }}
        />
      )}
    </DetailDialog>
  );
}
