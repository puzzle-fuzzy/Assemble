import { Badge } from "@assemble/ui/badge";
import { subscribeContent } from "@assemble/ui/lib/content-changes";
import { Progress } from "@assemble/ui/progress";
import type { MediaClient } from "../client";
import { useMediaTranslation } from "../i18n";
import type { MediaJob } from "../model";

export function isActiveJob(job: MediaJob) {
  return job.status === "queued" || job.status === "running";
}
function deferred() {
  if (typeof Promise.withResolvers === "function")
    return Promise.withResolvers<void>();
  // 最低 macOS 13 的旧 WebKit 不提供该方法，不能因进度订阅提高系统要求。
  let resolve!: () => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<void>((accept, decline) => {
    resolve = accept;
    reject = decline;
  });
  return { promise, resolve, reject };
}
export async function watchMediaJob(
  client: MediaClient,
  initial: MediaJob,
  signal: AbortSignal,
  onJob: (job: MediaJob) => void,
): Promise<MediaJob> {
  let job = initial;
  onJob(job);
  if (!isActiveJob(job)) return job;
  let dirty = true;
  let waiting: ReturnType<typeof deferred> | null = null;
  const wake = () => {
    dirty = true;
    waiting?.resolve();
  };
  const stop = () => waiting?.reject(new DOMException("Aborted", "AbortError"));
  const release = subscribeContent(["mediaJobs", "media"], wake);
  signal.addEventListener("abort", stop, { once: true });
  try {
    while (isActiveJob(job)) {
      signal.throwIfAborted();
      if (!dirty) {
        waiting = deferred();
        await waiting.promise;
        waiting = null;
      }
      signal.throwIfAborted();
      dirty = false;
      job = await client.job(job.id, signal);
      signal.throwIfAborted();
      onJob(job);
    }
    return job;
  } finally {
    release();
    signal.removeEventListener("abort", stop);
  }
}
export function MediaJobStatus({
  job,
  compact = false,
}: {
  job: MediaJob;
  compact?: boolean;
}) {
  const { t } = useMediaTranslation();
  const known =
    job.completedItems !== null &&
    job.totalItems !== null &&
    job.totalItems > 0;
  return (
    <div
      role={compact && job.status === "failed" ? "alert" : "status"}
      aria-live="polite"
      className="flex flex-col gap-2"
    >
      <div className="flex flex-wrap items-center gap-2">
        {compact ? (
          <span
            className={
              job.status === "failed"
                ? "text-sm font-medium text-destructive"
                : "text-sm text-muted-foreground"
            }
          >
            {isActiveJob(job) && job.stage
              ? t(`import.${job.stage}`)
              : t(`gallerySync.${job.status}`)}
          </span>
        ) : (
          <Badge
            variant={job.status === "failed" ? "destructive" : "secondary"}
          >
            {t(`import.${job.status}`)}
          </Badge>
        )}
        {job.stage && !compact && (
          <span className="text-sm">{t(`import.${job.stage}`)}</span>
        )}
      </div>
      {known && (!compact || isActiveJob(job)) && (
        <>
          <Progress
            value={Math.min(
              100,
              (100 * (job.completedItems ?? 0)) / (job.totalItems ?? 1),
            )}
            aria-label={t(`import.${job.stage ?? job.status}`)}
          />
          <p className="text-sm text-muted-foreground">
            {t("import.progress", {
              done: job.completedItems,
              total: job.totalItems,
            })}
          </p>
        </>
      )}
      {!compact && (
        <p className="break-all text-xs text-muted-foreground">
          {t("import.jobId", { id: job.id })}
        </p>
      )}
      {job.errorCode && (
        <p className="text-sm text-destructive">
          {t(`error.${job.errorCode}`, { defaultValue: t("error.generic") })}
        </p>
      )}
    </div>
  );
}
