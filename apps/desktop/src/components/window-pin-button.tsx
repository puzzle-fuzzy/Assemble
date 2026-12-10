import { Button } from "@assemble/ui/button";
import { Pin } from "lucide-react";
import { useEffect, useState } from "react";
import { toast } from "sonner";
import type { Bridge } from "@/lib/bridge";
import { uiText } from "@/lib/i18n";

export function WindowPinButton({
  source,
}: {
  source: Pick<Bridge, "mainWindowAlwaysOnTop">;
}) {
  const [pinned, setPinned] = useState(false);
  const [pending, setPending] = useState(true);

  useEffect(() => {
    let active = true;
    void source.mainWindowAlwaysOnTop().then(
      (current) => {
        if (active) {
          setPinned(current);
          setPending(false);
        }
      },
      () => {
        if (active) setPending(false);
      },
    );
    return () => {
      active = false;
    };
  }, [source]);

  async function togglePin() {
    if (pending) return;
    setPending(true);
    try {
      setPinned(await source.mainWindowAlwaysOnTop(!pinned));
    } catch {
      toast.error(uiText("windowPinFailed"));
    } finally {
      setPending(false);
    }
  }

  return (
    <Button
      type="button"
      size="icon"
      variant={pinned ? "default" : "ghost"}
      aria-label={uiText("windowPin")}
      aria-pressed={pinned}
      title={uiText(pinned ? "windowUnpin" : "windowPin")}
      disabled={pending}
      onClick={() => void togglePin()}
    >
      <Pin aria-hidden="true" />
    </Button>
  );
}
