// Shortcuts: the legacy list, read-only as it was, and the bindings this app has today.
import { signal, Text, View } from "nsh";
import { settingBool, t } from "../../store";
import { SearchField } from "../../ui/inputs";
import { shortcutLabel } from "../../ui/keys";
import { Kbd } from "../../ui/kit";
import { Row, SectionCard } from "../../ui/surfaces";

interface Shortcut {
  group: "scNavigation" | "scTasks" | "scPanels" | "scComposer";
  label: string;
  keys: string;
}

export function Shortcuts() {
  const query = signal("");
  // Read inside the render below so the Send and Newline rows follow "Send with Enter".
  const legacy = (): Shortcut[] => [
    { group: "scNavigation", label: t("settings.shortcut.newProject"), keys: shortcutLabel({ mod: true, key: "n" }) },
    { group: "scNavigation", label: t("settings.shortcut.settings"), keys: shortcutLabel({ mod: true, key: "," }) },
    { group: "scNavigation", label: t("settings.shortcut.search"), keys: shortcutLabel({ mod: true, key: "k" }) },
    { group: "scTasks", label: t("settings.shortcut.newTask"), keys: shortcutLabel({ mod: true, shift: true, key: "n" }) },
    { group: "scTasks", label: t("settings.shortcut.composer"), keys: shortcutLabel({ mod: true, shift: true, key: "m" }) },
    { group: "scTasks", label: t("settings.shortcut.stop"), keys: shortcutLabel({ mod: true, shift: true, key: "s" }) },
    { group: "scPanels", label: t("settings.shortcut.leftPanel"), keys: shortcutLabel({ mod: true, key: "b" }) },
    { group: "scPanels", label: t("settings.shortcut.rightPanel"), keys: shortcutLabel({ mod: true, shift: true, key: "b" }) },
    { group: "scPanels", label: t("settings.shortcut.panelTabs"), keys: `${shortcutLabel({ alt: true, key: "1" })}…9` },
    {
      group: "scComposer",
      label: t("settings.shortcut.send"),
      keys: settingBool("enterToSend") ? shortcutLabel({ key: "enter" }) : shortcutLabel({ mod: true, key: "enter" }),
    },
    {
      group: "scComposer",
      label: t("settings.shortcut.newline"),
      keys: settingBool("enterToSend") ? shortcutLabel({ shift: true, key: "enter" }) : shortcutLabel({ key: "enter" }),
    },
  ];
  const matches = (text: string): boolean => text.toLowerCase().includes(query().trim().toLowerCase());
  const groups = ["scNavigation", "scTasks", "scPanels", "scComposer"] as const;
  return (
    <View class="gap-4" accessibilityLabel="section-shortcuts">
      {/* The legacy search: the magnifier inside the field, its text in the field's own row. */}
      <View class="flex-row">
        <SearchField label={t("settings.shortcuts.search")} value={query()} onChange={(value) => query.set(value)} placeholder={t("settings.shortcuts.search")} />
      </View>
      {groups.map((group) => {
        const rows = () => legacy().filter((row) => row.group === group && matches(`${row.label} ${row.keys}`));
        return rows().length === 0 ? null : (
          <SectionCard title={t(group)} icon="command">
            {rows().map((row) => (
              <Row label={row.label}>
                <Kbd keys={row.keys} />
              </Row>
            ))}
          </SectionCard>
        );
      })}
      {legacy().every((row) => !matches(`${row.label} ${row.keys}`)) ? (
        <Text class="px-1 py-6 text-center text-xs text-muted-foreground">{t("common.noResults")}</Text>
      ) : null}
    </View>
  );
}
