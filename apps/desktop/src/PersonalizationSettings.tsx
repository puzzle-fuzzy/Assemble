import {
  ACCENT_COLORS,
  type AccentColor,
  useDisplayPreferences,
} from "@assemble/display";
import { Button } from "@assemble/ui/button";
import {
  Card,
  CardAction,
  CardContent,
  CardHeader,
  CardTitle,
} from "@assemble/ui/card";
import { Field, FieldGroup, FieldLabel } from "@assemble/ui/field";
import { useUiTranslation } from "@assemble/ui/lib/i18n";
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@assemble/ui/select";
import { Slider } from "@assemble/ui/slider";
import { MonitorIcon, MoonIcon, SunIcon } from "lucide-react";
import { useId } from "react";
import { useDesktopTranslation } from "@/lib/i18n";

function Swatch({ color }: { color: AccentColor }) {
  return (
    <span
      aria-hidden="true"
      data-accent-swatch={color}
      className="size-3 shrink-0 rounded-full ring-1 ring-foreground/10"
    />
  );
}

export function PersonalizationSettings() {
  const { t } = useDesktopTranslation();
  const { t: displayText } = useUiTranslation();
  const {
    language,
    theme,
    accentColor,
    radius,
    setLanguage,
    setTheme,
    setAccentColor,
    setRadius,
    resetPersonalization,
  } = useDisplayPreferences();
  const prefix = useId();
  return (
    <Card aria-labelledby={`${prefix}-title`}>
      <CardHeader>
        <CardTitle id={`${prefix}-title`}>{t("personalization")}</CardTitle>
        <CardAction>
          <Button
            size="sm"
            variant="ghost"
            disabled={accentColor === "blue" && radius === 10}
            onClick={resetPersonalization}
          >
            {t("resetPersonalization")}
          </Button>
        </CardAction>
      </CardHeader>
      <CardContent>
        <FieldGroup>
          <Field orientation="responsive">
            <FieldLabel htmlFor={`${prefix}-language`}>
              {displayText("language")}
            </FieldLabel>
            <Select
              value={language}
              onValueChange={(value) => {
                if (value === "zh-CN" || value === "en") setLanguage(value);
              }}
            >
              <SelectTrigger
                id={`${prefix}-language`}
                className="w-full @md/field-group:min-w-52"
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent position="popper" align="end">
                <SelectGroup>
                  <SelectItem value="zh-CN">
                    <span lang="zh-CN">简体中文</span>
                  </SelectItem>
                  <SelectItem value="en">
                    <span lang="en">English</span>
                  </SelectItem>
                </SelectGroup>
              </SelectContent>
            </Select>
          </Field>
          <Field orientation="responsive">
            <FieldLabel htmlFor={`${prefix}-appearance`}>
              {displayText("appearance")}
            </FieldLabel>
            <Select
              value={theme}
              onValueChange={(value) => {
                if (value === "light" || value === "dark" || value === "system")
                  setTheme(value);
              }}
            >
              <SelectTrigger
                id={`${prefix}-appearance`}
                className="w-full @md/field-group:min-w-52"
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent position="popper" align="end">
                <SelectGroup>
                  <SelectItem value="light">
                    <SunIcon aria-hidden="true" />
                    {displayText("light")}
                  </SelectItem>
                  <SelectItem value="dark">
                    <MoonIcon aria-hidden="true" />
                    {displayText("dark")}
                  </SelectItem>
                  <SelectItem value="system">
                    <MonitorIcon aria-hidden="true" />
                    {displayText("system")}
                  </SelectItem>
                </SelectGroup>
              </SelectContent>
            </Select>
          </Field>
          <Field orientation="responsive">
            <FieldLabel htmlFor={`${prefix}-color`}>
              {t("themeColor")}
            </FieldLabel>
            <Select
              value={accentColor}
              onValueChange={(value) => {
                if (ACCENT_COLORS.includes(value as AccentColor))
                  setAccentColor(value as AccentColor);
              }}
            >
              <SelectTrigger
                id={`${prefix}-color`}
                className="w-full @md/field-group:min-w-52"
              >
                <SelectValue>
                  <Swatch color={accentColor} />
                  {t(`themeColor_${accentColor}`)}
                </SelectValue>
              </SelectTrigger>
              <SelectContent position="popper" align="end">
                <SelectGroup>
                  {ACCENT_COLORS.map((color) => (
                    <SelectItem key={color} value={color}>
                      <Swatch color={color} />
                      {t(`themeColor_${color}`)}
                    </SelectItem>
                  ))}
                </SelectGroup>
              </SelectContent>
            </Select>
          </Field>
          <Field>
            <div className="flex items-center justify-between gap-3">
              <FieldLabel
                id={`${prefix}-radius-label`}
                htmlFor={`${prefix}-radius`}
              >
                {t("cornerRadius")}
              </FieldLabel>
              <output
                htmlFor={`${prefix}-radius`}
                className="text-sm tabular-nums text-muted-foreground"
              >
                {radius} px
              </output>
            </div>
            <Slider
              id={`${prefix}-radius`}
              min={0}
              max={16}
              step={1}
              value={[radius]}
              aria-labelledby={`${prefix}-radius-label`}
              onValueChange={([value]) => {
                if (value !== undefined) setRadius(value);
              }}
            />
            <div
              aria-hidden="true"
              className="flex justify-between text-xs text-muted-foreground"
            >
              <span>{t("radiusSquare")}</span>
              <span>{t("radiusRounded")}</span>
            </div>
          </Field>
        </FieldGroup>
      </CardContent>
    </Card>
  );
}
