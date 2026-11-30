import { Alert, AlertDescription } from "@assemble/ui/alert";
import { Badge } from "@assemble/ui/badge";
import { Button } from "@assemble/ui/button";
import { DataTable, type DataTableColumn } from "@assemble/ui/data-table";
import { Field, FieldDescription, FieldLabel } from "@assemble/ui/field";
import { Input } from "@assemble/ui/input";
import { PlusIcon } from "lucide-react";
import { useId, useState } from "react";
import { useAdminTranslation } from "../lib/i18n";
import {
  createSite,
  decodeSites,
  type Site,
  siteSlugPattern,
  sitesPath,
} from "../lib/sites-api";
import { useSitesTranslation } from "../lib/sites-i18n";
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
import { SiteVersionsDialog } from "./site-versions-dialog";

function CreateSiteDialog({
  session,
  onAccessFailure,
  onCreated,
  onClose,
}: SiteAccess & { onCreated: (site: Site) => void; onClose: () => void }) {
  const { t } = useSitesTranslation();
  const key = useId();
  const [slug, setSlug] = useState("");
  const { pending, failure, clearFailure, run } =
    useSiteMutation(onAccessFailure);
  return (
    <DetailDialog title={t("newSite")} onClose={onClose} dismissible={!pending}>
      <form
        className="flex flex-col gap-4"
        onSubmit={(event) => {
          event.preventDefault();
          void run(
            (signal) => createSite(slug, session.csrfToken, signal),
            onCreated,
          );
        }}
      >
        <Field>
          <FieldLabel htmlFor={key}>{t("slug")}</FieldLabel>
          <Input
            id={key}
            aria-describedby={`${key}-hint`}
            required
            maxLength={63}
            pattern={siteSlugPattern}
            autoCapitalize="none"
            spellCheck={false}
            value={slug}
            disabled={pending}
            onChange={(event) => {
              setSlug(event.currentTarget.value.toLowerCase());
              clearFailure();
            }}
          />
          <FieldDescription id={`${key}-hint`}>
            {t("slugHint")}
          </FieldDescription>
        </Field>
        {failure && <SiteFailure failure={failure} />}
        <div className="flex justify-end gap-2">
          <Button
            type="button"
            variant="outline"
            disabled={pending}
            onClick={onClose}
          >
            {t("cancel")}
          </Button>
          <Button type="submit" disabled={pending}>
            {t(pending ? "creating" : "create")}
          </Button>
        </div>
      </form>
    </DetailDialog>
  );
}

export function SitesPage(access: SiteAccess) {
  const { t } = useSitesTranslation();
  const { t: admin } = useAdminTranslation();
  const { resource, retry, update } = useResource(
    sitesPath,
    access.onAccessFailure,
    decodeSites,
  );
  const [creating, setCreating] = useState(false);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  if (resource.phase === "loading") return <LoadingContent />;
  if (resource.phase === "error") return <SiteLoadFailure retry={retry} />;
  const { sites, configured } = resource.value;
  const selected = sites.find((site) => site.id === selectedId);
  const columns: DataTableColumn<Site>[] = [
    {
      id: "slug",
      label: t("name"),
      hideable: false,
      cell: (site) => site.slug,
    },
    {
      id: "status",
      label: t("status"),
      cell: (site) =>
        site.liveVersionId ? <Badge>{t("live")}</Badge> : t("unpublished"),
    },
    {
      id: "actions",
      label: admin("common.actions"),
      hideable: false,
      cell: (site) => (
        <div className="flex flex-wrap items-center gap-2">
          <Button
            size="sm"
            variant="outline"
            aria-label={t("manage", { slug: site.slug })}
            onClick={() => setSelectedId(site.id)}
          >
            {t("history")}
          </Button>
          <SiteLink
            url={configured ? site.liveUrl : null}
            label={t("viewLive")}
          />
        </div>
      ),
    },
  ];
  return (
    <>
      {!configured && (
        <Alert>
          <AlertDescription>{t("disabled")}</AlertDescription>
        </Alert>
      )}
      <DataTable
        variant="management"
        defaultPageSize={20}
        label={t("sites")}
        data={sites}
        columns={columns}
        getRowLabel={(site) => site.slug}
        selectable={false}
        reorderable={false}
        emptyState={<EmptyMessage>{t("noSites")}</EmptyMessage>}
        actions={
          <>
            <Button variant="outline" onClick={retry}>
              {t("refresh")}
            </Button>
            <Button disabled={!configured} onClick={() => setCreating(true)}>
              <PlusIcon data-icon="inline-start" aria-hidden="true" />
              {t("newSite")}
            </Button>
          </>
        }
      />
      {creating && (
        <CreateSiteDialog
          {...access}
          onClose={() => setCreating(false)}
          onCreated={(site) => {
            update((previous) => ({
              ...previous,
              sites: [...previous.sites, site],
            }));
            setCreating(false);
            setSelectedId(site.id);
          }}
        />
      )}
      {selected && !creating && (
        <SiteVersionsDialog
          key={selected.id}
          site={selected}
          access={access}
          configured={configured}
          onClose={() => setSelectedId(null)}
          onSiteUpdated={(changed) => {
            update((previous) => ({
              ...previous,
              sites: previous.sites.map((site) =>
                site.id === changed.id ? changed : site,
              ),
            }));
          }}
          onReload={retry}
        />
      )}
    </>
  );
}
