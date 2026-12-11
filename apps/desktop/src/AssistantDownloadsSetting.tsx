import { ErrorToast } from "@assemble/ui/sonner";
import { Switch } from "@assemble/ui/switch";
import { useId, useState } from "react";
import { type Bridge, toBridgeError } from "@/lib/bridge";
import {
  downloadError,
  downloadText as t,
  useDownloadTranslation,
} from "@/lib/download-i18n";

export function AssistantDownloadsSetting({
  source,
  enabled,
}: {
  source: Bridge;
  enabled: boolean;
}) {
  useDownloadTranslation();
  const id = useId();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  async function change(value: boolean) {
    if (pending) return;
    setPending(true);
    setError(null);
    try {
      await source.downloadSetAssistantAllowed(value);
    } catch (cause) {
      setError(toBridgeError(cause).code);
    } finally {
      setPending(false);
    }
  }
  return (
    <Field orientation="horizontal">
      <FieldContent className="min-w-0">
        <FieldLabel htmlFor={id}>{t("assistantAllowed")}</FieldLabel>
      </FieldContent>
      <Switch
        id={id}
        aria-label={t("assistantAllowed")}
        checked={enabled}
        disabled={pending}
        onCheckedChange={(checked) => void change(checked)}
      />
      <ErrorToast message={error ? downloadError(error) : null} />
    </Field>
  );
}

import { Field, FieldContent, FieldLabel } from "@assemble/ui/field";
