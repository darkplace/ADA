// Notifications: what the app may tell you and when it must stay quiet, plus how long finished
// tasks are kept. Stored; delivery and cleanup belong to later phases and the page says so.
import { Text, View } from "nsh";
import { TimeField } from "nsh/base";
import { sessionsTab } from "../../workspace";
import { settingsSection, saveSettings, settingBool, settingStr, t } from "../../store";
import { SettingSwitch } from "./controls";
import { Row, SectionCard, Stat } from "../../ui/surfaces";
import { ActionButton, DISABLED, round } from "../../ui/kit";

const TIME = /^([01]\d|2[0-3]):[0-5]\d$/;

const minutes = (value: string): number => {
  const [h, m] = value.split(":").map(Number);
  return Number.isFinite(h) ? Math.max(0, Math.min(1440, h * 60 + (Number.isFinite(m) ? m : 0))) : 0;
};

/** The day as a bar, with the quiet window drawn on it (it wraps past midnight). */
function QuietTimeline() {
  const spans = (): [number, number][] => {
    const from = minutes(settingStr("quietHoursStart"));
    const to = minutes(settingStr("quietHoursEnd"));
    return from === to ? [] : from < to ? [[from, to]] : [[0, to], [from, 1440]];
  };
  return (
    <View class="gap-1 px-4 pb-3" accessibilityLabel="quiet-timeline">
      <View class="h-2 rounded-full bg-background">
        {spans().map(([a, b]) => (
          <View
            class={settingBool("quietHoursEnabled") ? "absolute inset-y-0 rounded-full bg-primary" : "absolute inset-y-0 rounded-full bg-muted-foreground"}
            style={{ left: `${(a / 1440) * 100}%`, width: `${((b - a) / 1440) * 100}%` }}
          />
        ))}
      </View>
      <View class="flex-row justify-between">
        {["00", "06", "12", "18", "24"].map((hour) => (
          <Text class="text-xs text-muted-foreground">{hour}</Text>
        ))}
      </View>
    </View>
  );
}

export function Notifications() {
  const off = () => !settingBool("nativeNotifications");
  const enabledEvents = () =>
    [settingBool("notifyOnCompletion"), settingBool("notifyOnError"), settingBool("notifyOnQuestion")].filter(Boolean).length;
  const state = (on: boolean) => (on ? t("settings.notifications.enabled") : t("settings.notifications.disabled"));
  const timeField = (field: "quietHoursStart" | "quietHoursEnd", label: string) => {
    const val = () => {
      const current = settingStr(field);
      return TIME.test(current) ? current : "00:00";
    };
    return (
      <Row label={label}>
        <TimeField
          accessibilityLabel={label}
          value={val()}
          hourCycle="h23"
          precision="minute"
          disabled={!settingBool("quietHoursEnabled")}
          onChange={(event) => {
            if (TIME.test(event.value) && event.value !== settingStr(field)) {
              saveSettings({ [field]: event.value });
            }
          }}
          class={`h-9 w-32 max-w-full flex-row items-center justify-center gap-0.5 border border-border/80 bg-input px-3 hover:border-ring/70 focus-within:border-ring focus-within:ring-2 focus-within:ring-ring/30 ${DISABLED} ${round("control")}`}
          segmentClass={`px-1 py-0.5 ${round("chip")} font-mono text-sm tabular-nums text-foreground focus:bg-primary/20 focus:text-primary ${DISABLED}`}
          separatorClass="font-mono text-sm text-muted-foreground"
        />
      </Row>
    );
  };
  return (
    <View class="gap-4" accessibilityLabel="section-notifications">
      <View class="flex-row flex-wrap gap-2">
        <Stat label={t("settings.nativeNotifications")} value={state(settingBool("nativeNotifications"))} />
        <Stat label={t("settings.notifications.events")} value={`${enabledEvents()}/3 ${t("settings.notifications.enabled")}`} />
        <Stat
          label={t("settings.quietHours")}
          value={settingBool("quietHoursEnabled") ? `${settingStr("quietHoursStart")}–${settingStr("quietHoursEnd")}` : state(false)}
        />
      </View>
      <SectionCard title={t("settings.notifications.events")} icon="bell">
        <SettingSwitch field="nativeNotifications" label={t("settings.nativeNotifications")} help={t("settings.help.nativeNotifications")} />
        <SettingSwitch field="notifyOnCompletion" label={t("settings.notifyOnCompletion")} disabled={off()} />
        <SettingSwitch field="notifyOnError" label={t("settings.notifyOnError")} disabled={off()} />
        <SettingSwitch field="notifyOnQuestion" label={t("settings.notifyOnQuestion")} disabled={off()} />
      </SectionCard>
      <SectionCard title={t("settings.quietHours")} icon="history">
        <SettingSwitch field="quietHoursEnabled" label={t("settings.quietHours")} help={t("settings.help.quietHours")} />
        {timeField("quietHoursStart", t("settings.quietFrom"))}
        {timeField("quietHoursEnd", t("settings.quietTo"))}
        <QuietTimeline />
      </SectionCard>
      <SectionCard title={t("settings.retention")} icon="history" info={t("settings.sessionRetentionInfo")}>
        <View class="items-start px-5 py-3">
          <ActionButton
            small
            icon="History"
            label={t("settings.tab.sessions")}
            accessibilityLabel="open-session-retention"
            onPress={() => {
              sessionsTab.set("retention");
              settingsSection.set("sessions");
            }}
          />
        </View>
      </SectionCard>
    </View>
  );
}
