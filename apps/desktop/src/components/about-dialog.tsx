import { Avatar, AvatarFallback, AvatarImage } from "@assemble/ui/avatar";
import { Badge } from "@assemble/ui/badge";
import { Button } from "@assemble/ui/button";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@assemble/ui/dialog";
import { Blocks, ExternalLink, Globe } from "lucide-react";
import { toast } from "sonner";
import { type AboutLink, type Bridge, toBridgeError } from "@/lib/bridge";
import { formatBuildInfo } from "@/lib/build-info";
import { uiText } from "@/lib/i18n";
import { messageFor } from "@/lib/messages";

const TECHNOLOGIES = [
  "Rust",
  "Tauri 2",
  "React",
  "TypeScript",
  "SQLite",
  "Bun",
  "Tailwind CSS",
  "shadcn/ui",
] as const;

export function AboutDialog({
  source,
  open,
  onOpenChange,
  onCloseFocus,
}: {
  source: Pick<Bridge, "openAboutLink">;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onCloseFocus: () => void;
}) {
  async function openLink(target: AboutLink) {
    try {
      await source.openAboutLink(target);
    } catch (error) {
      toast.error(messageFor(toBridgeError(error)));
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        aria-describedby={undefined}
        className="max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-md motion-reduce:animate-none"
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          onCloseFocus();
        }}
      >
        <DialogHeader className="flex-row items-center gap-3 pr-8">
          <div className="flex size-11 shrink-0 items-center justify-center rounded-xl bg-muted">
            <Blocks className="size-6" aria-hidden="true" />
          </div>
          <div className="min-w-0 space-y-2">
            <DialogTitle>{uiText("about")} Assemble</DialogTitle>
            <p className="break-words select-text text-xs text-muted-foreground">
              {formatBuildInfo(__ASSEMBLE_BUILD__)}
            </p>
          </div>
        </DialogHeader>
        <dl className="grid gap-4 py-2 text-sm">
          <div className="grid gap-1">
            <dt className="text-muted-foreground">
              {uiText("connectedService")}
            </dt>
            <dd>
              <Button
                type="button"
                variant="link"
                className="h-auto min-h-8 max-w-full justify-start p-0 text-foreground"
                onClick={() => void openLink("service")}
              >
                <Globe aria-hidden="true" />
                <span className="min-w-0 break-all whitespace-normal text-left select-text">
                  {__ASSEMBLE_BUILD__.website}
                </span>
                <ExternalLink
                  aria-hidden="true"
                  className="text-muted-foreground"
                />
              </Button>
            </dd>
          </div>
          <div className="grid gap-1">
            <dt className="text-muted-foreground">GitHub</dt>
            <dd>
              <Button
                type="button"
                variant="link"
                className="h-auto min-h-8 max-w-full justify-start p-0 text-foreground"
                onClick={() => void openLink("repository")}
              >
                <span className="min-w-0 break-all whitespace-normal text-left select-text">
                  github.com/puzzle-fuzzy/Assemble
                </span>
                <ExternalLink
                  aria-hidden="true"
                  className="text-muted-foreground"
                />
              </Button>
            </dd>
          </div>
        </dl>
        <section className="space-y-3 border-t pt-4">
          <h3 className="text-sm font-medium">{uiText("developers")}</h3>
          <Button
            type="button"
            variant="ghost"
            className="h-auto w-full justify-start gap-3 px-2 py-2"
            onClick={() => void openLink("developer")}
          >
            <Avatar size="lg">
              <AvatarImage
                src="https://avatars.githubusercontent.com/u/278677550?v=4&size=80"
                alt=""
                referrerPolicy="no-referrer"
              />
              <AvatarFallback>烟</AvatarFallback>
            </Avatar>
            <span className="grid gap-1 text-left">
              <span>烟熏三文鱼</span>
              <span className="text-xs text-muted-foreground">
                puzzle-fuzzy
              </span>
            </span>
            <ExternalLink
              aria-hidden="true"
              className="ml-auto text-muted-foreground"
            />
          </Button>
        </section>
        <section className="space-y-3 border-t pt-4">
          <h3 className="text-sm font-medium">{uiText("technologyStack")}</h3>
          <ul className="flex flex-wrap gap-2">
            {TECHNOLOGIES.map((name) => (
              <li key={name}>
                <Badge variant="secondary">{name}</Badge>
              </li>
            ))}
          </ul>
        </section>
      </DialogContent>
    </Dialog>
  );
}
