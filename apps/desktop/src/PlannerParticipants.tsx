import { Checkbox } from "@assemble/ui/checkbox";
import { LoadingState } from "@assemble/ui/loading-state";
import { useEffect, useId, useRef, useState } from "react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { type Bridge, toBridgeError } from "@/lib/bridge";
import { uiText, useDesktopTranslation } from "@/lib/i18n";
import type { PlannerContact, ScheduleParticipants } from "@/lib/types";

export function PlannerPeople({
  contacts,
}: {
  contacts: readonly PlannerContact[];
}) {
  return contacts.map((contact) => (
    <Badge
      key={contact.id}
      variant="secondary"
      data-planner-person={contact.id}
    >
      {contact.name}
    </Badge>
  ));
}

/** 一起的人独立保存，绝不把名字写进日程标题或改动日程时间。账户切换由父级 key 卸载。 */
export function PlannerParticipants({
  source,
  scheduleId,
  onChanged,
  onLoaded,
}: {
  source: Bridge;
  scheduleId: string;
  onChanged: (value: ScheduleParticipants) => void;
  onLoaded?: (value: ScheduleParticipants) => void;
}) {
  useDesktopTranslation();
  const inputId = useId();
  const [contacts, setContacts] = useState<PlannerContact[]>([]);
  const [current, setCurrent] = useState<ScheduleParticipants | null>(null);
  const [selected, setSelected] = useState<string[]>([]);
  const [query, setQuery] = useState("");
  const [attempt, setAttempt] = useState(0);
  const [loading, setLoading] = useState(true);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [conflict, setConflict] = useState(false);
  const [saved, setSaved] = useState(false);
  const generation = useRef(0);
  const loaded = useRef(onLoaded);
  loaded.current = onLoaded;
  // biome-ignore lint/correctness/useExhaustiveDependencies: 用户重试时必须重新读取同一日程的联系人。
  useEffect(() => {
    const token = ++generation.current;
    setLoading(true);
    setCurrent(null);
    setPending(false);
    setError(null);
    void Promise.all([
      source.plannerContacts(),
      source.scheduleParticipants(scheduleId),
    ]).then(
      ([all, value]) => {
        if (generation.current !== token) return;
        setContacts(all);
        setCurrent(value);
        setSelected(value.contacts.map((person) => person.id));
        loaded.current?.(value);
        setLoading(false);
      },
      () => {
        if (generation.current !== token) return;
        setError("plannerContactLoadFailed");
        setLoading(false);
      },
    );
    return () => {
      generation.current++;
    };
  }, [source, scheduleId, attempt]);

  const name = query.trim().replace(/^@/, "").trim();
  const needle = name.toLocaleLowerCase();
  const visible = contacts.filter(
    (person) =>
      selected.includes(person.id) ||
      person.name.toLocaleLowerCase().includes(needle),
  );
  const canAdd =
    name.length > 0 &&
    !contacts.some((person) => person.name.toLocaleLowerCase() === needle);
  const dirty =
    current !== null &&
    (selected.length !== current.contacts.length ||
      current.contacts.some((person) => !selected.includes(person.id)));

  async function add() {
    const token = generation.current;
    setPending(true);
    setError(null);
    setSaved(false);
    try {
      const person = await source.plannerContactCreate(name);
      if (generation.current !== token) return;
      setContacts((all) => [
        ...all.filter((item) => item.id !== person.id),
        person,
      ]);
      setSelected((ids) => [...new Set([...ids, person.id])]);
      setQuery("");
    } catch {
      if (generation.current === token) setError("plannerContactCreateFailed");
    } finally {
      if (generation.current === token) setPending(false);
    }
  }

  async function save() {
    if (!current) return;
    const token = generation.current;
    setPending(true);
    setError(null);
    setConflict(false);
    setSaved(false);
    try {
      const value = await source.setScheduleParticipants(
        scheduleId,
        current.version,
        selected,
      );
      if (generation.current !== token) return;
      setCurrent(value);
      setSelected(value.contacts.map((person) => person.id));
      setSaved(true);
      onChanged(value);
    } catch (reason: unknown) {
      if (generation.current !== token) return;
      // 版本冲突后重新读，不拿旧联系人集合覆盖另一端的修改。
      if (toBridgeError(reason).code === "VERSION_CONFLICT") {
        setConflict(true);
        setAttempt((value) => value + 1);
      } else setError("plannerParticipantSaveFailed");
    } finally {
      if (generation.current === token) setPending(false);
    }
  }

  return (
    <section
      className="flex flex-col gap-3"
      aria-label={uiText("plannerParticipants")}
    >
      <h3 className="text-sm font-medium">{uiText("plannerParticipants")}</h3>
      {loading ? (
        <LoadingState label={uiText("loadingScheduleEllipsis")} />
      ) : (
        <>
          <label htmlFor={inputId} className="sr-only">
            {uiText("plannerParticipantSearch")}
          </label>
          <Input
            id={inputId}
            value={query}
            placeholder={uiText("plannerParticipantSearch")}
            disabled={pending || !current}
            onChange={(event) => setQuery(event.target.value)}
          />
          {visible.length ? (
            <div className="flex max-h-48 flex-wrap gap-3 overflow-y-auto p-1">
              {visible.map((person) => (
                <label
                  key={person.id}
                  htmlFor={`${inputId}-${person.id}`}
                  className="flex items-center gap-2 text-sm"
                >
                  <Checkbox
                    id={`${inputId}-${person.id}`}
                    aria-label={person.name}
                    checked={selected.includes(person.id)}
                    disabled={pending || !current}
                    onCheckedChange={(checked) => {
                      setSelected((ids) =>
                        checked === true
                          ? [...ids, person.id]
                          : ids.filter((id) => id !== person.id),
                      );
                      setSaved(false);
                      setConflict(false);
                    }}
                  />
                  {person.name}
                </label>
              ))}
            </div>
          ) : (
            <p className="text-sm text-muted-foreground">
              {uiText("plannerNoContacts")}
            </p>
          )}
          <div className="flex flex-wrap gap-2">
            {canAdd ? (
              <Button
                variant="outline"
                disabled={pending || !current}
                onClick={() => void add()}
              >
                {uiText("plannerAddContact")} {name}
              </Button>
            ) : null}
            <Button disabled={pending || !dirty} onClick={() => void save()}>
              {uiText("plannerSaveParticipants")}
            </Button>
          </div>
          {saved ? (
            <p role="status" className="text-sm text-muted-foreground">
              {uiText("plannerSavedParticipants")}
            </p>
          ) : null}
        </>
      )}
      {error ? (
        <div role="alert" className="text-sm text-destructive">
          <p>{uiText(error)}</p>
          {!loading && !pending && !current ? (
            <Button
              variant="outline"
              onClick={() => setAttempt((value) => value + 1)}
            >
              {uiText("plannerRetry")}
            </Button>
          ) : null}
        </div>
      ) : null}
      {conflict ? (
        <p role="alert" className="text-sm text-destructive">
          {uiText("plannerParticipantsChanged")}
        </p>
      ) : null}
    </section>
  );
}
