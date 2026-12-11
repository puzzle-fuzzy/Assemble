import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@assemble/ui/dialog";
import { LoadingState } from "@assemble/ui/loading-state";
import { useEffect, useState } from "react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { LocatedText } from "@/LocatedText";
import type { Bridge } from "@/lib/bridge";
import { uiText, useDesktopTranslation } from "@/lib/i18n";
import { toLocalInput } from "@/lib/planner-text";
import type {
  PlannerContact,
  ScheduleParticipants,
  ScheduleView,
} from "@/lib/types";
import { PlannerParticipants, PlannerPeople } from "@/PlannerParticipants";

/** 详情按 ID 重读；按天打开时显示该版本对应的场次，原始时间仍交给编辑表单。 */
export function PlannerScheduleDetail({
  source,
  scheduleId,
  occurrence,
  onClose,
  onEdit,
  onChanged,
}: {
  source: Bridge;
  scheduleId: string;
  occurrence?: { startAt: string; endAt?: string; version: number };
  onClose: () => void;
  onEdit: (schedule: ScheduleView) => void;
  onChanged: (id: string, value: ScheduleParticipants) => void;
}) {
  useDesktopTranslation();
  const [item, setItem] = useState<ScheduleView | null>(null);
  const [people, setPeople] = useState<PlannerContact[]>([]);
  const [attempt, setAttempt] = useState(0);
  const [failed, setFailed] = useState(false);
  // biome-ignore lint/correctness/useExhaustiveDependencies: 用户重试或保存关联后重新读取准确的日程正文和版本。
  useEffect(() => {
    let active = true;
    setItem(null);
    setFailed(false);
    void source.scheduleGet(scheduleId).then(
      (schedule) => {
        if (!active) return;
        setItem(schedule);
        setPeople(schedule.participants ?? []);
      },
      () => {
        if (active) setFailed(true);
      },
    );
    return () => {
      active = false;
    };
  }, [source, scheduleId, attempt]);

  const displayedTime =
    item && occurrence?.version === item.version ? occurrence : item;

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <DialogContent
        className="max-h-[85vh] overflow-y-auto sm:max-w-xl"
        data-schedule-detail={scheduleId}
      >
        <DialogHeader>
          <DialogTitle className="flex flex-wrap items-center gap-2 pr-8">
            <PlannerPeople contacts={people} />
            <span>{item?.title ?? uiText("plannerScheduleDetail")}</span>
          </DialogTitle>
          <DialogDescription>
            {uiText("plannerScheduleDetail")}
          </DialogDescription>
        </DialogHeader>
        {failed ? (
          <div role="alert" className="flex flex-col gap-2">
            <p>{uiText("plannerLoadFailed")}</p>
            <Button
              variant="outline"
              onClick={() => setAttempt((value) => value + 1)}
            >
              {uiText("plannerRetry")}
            </Button>
          </div>
        ) : item && displayedTime ? (
          <>
            {item.status ? (
              <Badge variant="outline">
                {uiText(
                  item.status === "done"
                    ? "plannerStatusDone"
                    : item.status === "cancelled"
                      ? "plannerStatusCancelled"
                      : "plannerStatusUpcoming",
                )}
              </Badge>
            ) : null}
            <p className="text-sm text-muted-foreground">
              <time dateTime={displayedTime.startAt}>
                {toLocalInput(displayedTime.startAt).replace("T", " ")}
              </time>
              {displayedTime.endAt ? (
                <>
                  {" "}
                  –{" "}
                  <time dateTime={displayedTime.endAt}>
                    {toLocalInput(displayedTime.endAt).replace("T", " ")}
                  </time>
                </>
              ) : null}
            </p>
            {item.location ? (
              <p className="text-sm">
                <LocatedText
                  text={item.location.label}
                  locations={[item.location]}
                  onOpen={(label) => {
                    void source
                      .openRecordLocation("schedule", item.id, label)
                      .catch(() => setFailed(true));
                  }}
                />
              </p>
            ) : null}
            {item.notes ? (
              <p className="whitespace-pre-wrap text-sm">{item.notes}</p>
            ) : null}
            <PlannerParticipants
              source={source}
              scheduleId={item.id}
              onLoaded={(value) => setPeople(value.contacts)}
              onChanged={(value) => {
                setPeople(value.contacts);
                onChanged(item.id, value);
                // 关联和正文共享版本；重新读取正文，不能给旧标题套上新版本再编辑。
                setAttempt((current) => current + 1);
              }}
            />
            {!item.status || item.status === "upcoming" ? (
              <Button variant="outline" onClick={() => onEdit(item)}>
                {uiText("editSchedule")}
              </Button>
            ) : null}
          </>
        ) : (
          <LoadingState label={uiText("loadingScheduleEllipsis")} />
        )}
      </DialogContent>
    </Dialog>
  );
}
