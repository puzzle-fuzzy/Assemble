// 与管理端沿用 sidebar-13 的文字菜单；窄窗口通过共享菜单组件切换整页内容。

import { Button } from "@assemble/ui/button";
import { DisplayPreferencesItems } from "@assemble/ui/display-preferences";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from "@assemble/ui/dropdown-menu";
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarGroupContent,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  useSidebar,
} from "@assemble/ui/sidebar";
import { SidebarAccountMenu } from "@assemble/ui/sidebar-account-menu";
import {
  ArrowLeftRight,
  CalendarClock,
  Cloud,
  ContactRound,
  Download,
  Film,
  Globe,
  InfoIcon,
  LogOutIcon,
  MenuIcon,
  Monitor,
  NotebookPen,
  PanelLeftClose,
  PanelLeftOpen,
  Settings2,
  TextCursorInput,
  UserRound,
} from "lucide-react";
import { useRef } from "react";
import { downloadText } from "@/lib/download-i18n";
import { uiText, useDesktopTranslation } from "@/lib/i18n";
import { localSitesText } from "@/lib/local-sites-i18n";
import { memoText } from "@/lib/memo-i18n";
import { remoteText } from "@/lib/remote-i18n";
import { sharedTextText } from "@/lib/shared-text-i18n";
import type { SessionView } from "@/lib/types";
import { cn } from "@/lib/utils";

export function desktopModules() {
  return [
    { id: "transfers", label: uiText("fileTransfers"), icon: ArrowLeftRight },
    { id: "drive", label: uiText("cloudDrive"), icon: Cloud },
    { id: "downloads", label: downloadText("title"), icon: Download },
    { id: "localSites", label: localSitesText("title"), icon: Globe },
    { id: "media", label: uiText("moviesAndTV"), icon: Film },
    { id: "memos", label: memoText("title"), icon: NotebookPen },
    { id: "remote", label: remoteText("title"), icon: Monitor },
    {
      id: "planner",
      label: uiText("schedulesAndReminders"),
      icon: CalendarClock,
    },
    { id: "contacts", label: uiText("addressBook"), icon: ContactRound },
    { id: "account", label: uiText("accountCenter"), icon: UserRound },
    { id: "settings", label: uiText("deviceSettings"), icon: Settings2 },
    { id: "about", label: uiText("about"), icon: InfoIcon },
  ] as const;
}
export type DesktopModule = ReturnType<typeof desktopModules>[number]["id"];

function inAccountMenu(id: DesktopModule) {
  return id === "account" || id === "settings" || id === "about";
}

interface NavigationProps {
  section: DesktopModule;
  onNavigate: (section: DesktopModule) => void;
  onOpenSharedText: (trigger: HTMLElement | null) => void;
}

export function DesktopSidebar({
  section,
  onNavigate,
  onOpenSharedText,
  overlayTitlebar = false,
  canCollapse = false,
  session,
  pending,
  onSignOut,
  onNavigateFocus,
}: NavigationProps & {
  overlayTitlebar?: boolean;
  canCollapse?: boolean;
  session: SessionView | undefined;
  pending: boolean;
  onSignOut: () => void;
  onNavigateFocus: () => void;
}) {
  useDesktopTranslation();
  const { open } = useSidebar();
  const account = session?.phase === "signedIn" ? session.account : null;
  const identity = {
    name:
      account?.displayName ??
      (session?.phase === "signingIn"
        ? uiText("signingIn")
        : uiText("signedOut")),
    secondary:
      account?.email ??
      account?.username ??
      uiText("signInWithYourSystemBrowser"),
    avatarUrl: account?.avatarUrl ?? null,
  };
  return (
    <Sidebar
      id="desktop-sidebar"
      collapsible="none"
      className={cn(
        "hidden min-h-0 shrink-0",
        (!canCollapse || open) && "md:flex",
      )}
      aria-label={uiText("sidebar")}
      role="complementary"
    >
      {overlayTitlebar && (
        <div
          aria-hidden="true"
          className="h-12 shrink-0 select-none"
          data-tauri-drag-region
        />
      )}
      <SidebarContent>
        <SidebarGroup>
          <SidebarGroupContent>
            <nav aria-label={uiText("mainNavigation")}>
              <SidebarMenu>
                {desktopModules()
                  .filter(({ id }) => !inAccountMenu(id))
                  .map(({ id, label, icon: Icon }) => (
                    <SidebarMenuItem key={id}>
                      <SidebarMenuButton
                        onClick={() => onNavigate(id)}
                        isActive={section === id}
                        aria-label={label}
                        aria-current={section === id ? "page" : undefined}
                        aria-controls={`view-${id}`}
                      >
                        <Icon aria-hidden="true" />
                        <span>{label}</span>
                      </SidebarMenuButton>
                    </SidebarMenuItem>
                  ))}
                <SidebarMenuItem>
                  <SidebarMenuButton
                    aria-haspopup="dialog"
                    onClick={(event) => onOpenSharedText(event.currentTarget)}
                  >
                    <TextCursorInput aria-hidden="true" />
                    <span>{sharedTextText("title")}</span>
                  </SidebarMenuButton>
                </SidebarMenuItem>
              </SidebarMenu>
            </nav>
          </SidebarGroupContent>
        </SidebarGroup>
      </SidebarContent>
      <SidebarFooter>
        <SidebarAccountMenu
          identity={identity}
          label={uiText("accountMenu")}
          pending={pending}
          active={inAccountMenu(section)}
          onNavigateFocus={onNavigateFocus}
          groups={[
            desktopModules()
              .filter(({ id }) => inAccountMenu(id))
              .map(({ id, label, icon }) => ({
                label,
                icon,
                onSelect: () => onNavigate(id),
                focusPage: id !== "about",
                current: section === id,
              })),
            ...(account
              ? [
                  [
                    {
                      label: uiText("signOut"),
                      icon: LogOutIcon,
                      onSelect: onSignOut,
                    },
                  ],
                ]
              : []),
          ]}
        />
      </SidebarFooter>
    </Sidebar>
  );
}

export function DesktopSidebarToggle() {
  useDesktopTranslation();
  const { open, setOpen } = useSidebar();
  const label = uiText(open ? "collapseSidebar" : "expandSidebar");
  const Icon = open ? PanelLeftClose : PanelLeftOpen;
  return (
    <Button
      type="button"
      variant="ghost"
      size="icon"
      className="hidden md:inline-flex"
      aria-label={label}
      title={label}
      aria-expanded={open}
      aria-controls="desktop-sidebar"
      onClick={() => setOpen(!open)}
    >
      <Icon aria-hidden="true" />
    </Button>
  );
}

export function DesktopMobileMenu({
  section,
  onNavigate,
  onOpenSharedText,
  onNavigateFocus,
}: NavigationProps & { onNavigateFocus: () => void }) {
  useDesktopTranslation();
  const focusPageOnClose = useRef(false);
  const openSharedTextOnClose = useRef(false);
  const menuTrigger = useRef<HTMLButtonElement>(null);
  const modules = desktopModules();
  const pageItem = ({
    id,
    label,
    icon: Icon,
  }: ReturnType<typeof desktopModules>[number]) => (
    <DropdownMenuRadioItem
      key={id}
      value={id}
      onSelect={() => {
        focusPageOnClose.current = id !== "about";
        onNavigate(id);
      }}
    >
      <Icon aria-hidden="true" />
      <span>{label}</span>
    </DropdownMenuRadioItem>
  );
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          ref={menuTrigger}
          variant="ghost"
          size="icon"
          className="md:hidden"
          aria-label={uiText("openNavigationMenu")}
        >
          <MenuIcon aria-hidden="true" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent
        align="start"
        onCloseAutoFocus={(event) => {
          if (openSharedTextOnClose.current) {
            event.preventDefault();
            openSharedTextOnClose.current = false;
            onOpenSharedText(menuTrigger.current);
            return;
          }
          if (focusPageOnClose.current) {
            event.preventDefault();
            focusPageOnClose.current = false;
            onNavigateFocus();
          }
        }}
      >
        <DropdownMenuRadioGroup value={section}>
          {modules.filter(({ id }) => !inAccountMenu(id)).map(pageItem)}
        </DropdownMenuRadioGroup>
        <DropdownMenuItem
          aria-haspopup="dialog"
          onSelect={() => {
            openSharedTextOnClose.current = true;
          }}
        >
          <TextCursorInput aria-hidden="true" />
          <span>{sharedTextText("title")}</span>
        </DropdownMenuItem>
        <DropdownMenuSeparator />
        <DropdownMenuSub>
          <DropdownMenuSubTrigger>
            <UserRound aria-hidden="true" />
            <span>{uiText("accountMenu")}</span>
          </DropdownMenuSubTrigger>
          <DropdownMenuSubContent>
            <DropdownMenuRadioGroup value={section}>
              {modules.filter(({ id }) => inAccountMenu(id)).map(pageItem)}
            </DropdownMenuRadioGroup>
          </DropdownMenuSubContent>
        </DropdownMenuSub>
        <DisplayPreferencesItems />
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
