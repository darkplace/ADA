import { Image, Scroll, Text, View, cleanup, computed, effect, signal, token, untracked, windowSize, type ViewRef } from "nsh";
import { Accordion, AccordionHeader, AccordionItem, AccordionPanel, AccordionTrigger, Button, ColorArea, ColorField, ColorPicker, ColorSlider, ColorSwatch, Input, Progress, ResizablePanel, ResizablePanelGroup, Select, Tab, Tabs } from "nsh/base";
import { failureFor, openPath } from "../fsopen";
import { chooseCatalogType, closeStudio, openGeneratorForType, refreshWorkflows, studioOpen, workflowEngine } from "../generate";
import { GLYPH_SIZE, Glyph, GlyphTile } from "../glyph";
import type { IconName } from "../icons";
import { type LibraryAsset, dataUriFor, fullOf, library, requestMediaBytes, thumbOf } from "../library";
import { selectedProject as currentProject, openStudio, screen, snapshot, t, viewerUiKitMode } from "../store";
import { UI_KIT_PICK_ROLES, type UiKitPickRole, exportUiKit, syncUiKitProjectAssets, uiKitExportError, uiKitExportedPath, uiKitExporting, uiKitProjectId, uiKitRecipes, uiKitRole, uiKitUrls } from "../ui-kit";
import { SliderField, Switch, SelectTrigger, selectItem, selectPopup } from "../ui/inputs";
import { ActionButton, ActionToolbar, ActionToolbarGroup, DISABLED, FOCUS, HintBox, IconButton, Tip, fullTip, round } from "../ui/kit";
import { DialogShell } from "../ui/overlays";
import { Badge, EmptyState, ErrorBanner, SectionCard } from "../ui/surfaces";
import { GenerateComposer } from "./panels/Generate";

const TOKEN_SWATCHES = (): string[] => [token("primary"), token("success"), token("warning"), token("destructive"), token("chart-3")];
const TYPE_FOR_ROLE: Record<UiKitPickRole, string> = { frame: "ui-frame", button: "ui-button", icon: "app-icon", logo: "logo", illustration: "ui-illustration", background: "ui-background" };
const ROLE_ICONS: Record<UiKitPickRole, IconName> = { frame: "LayoutTemplate", button: "Square", icon: "AppWindow", logo: "Sparkles", illustration: "Image", background: "Images" };
const roleLabel = (role: UiKitPickRole) => t(`kit.role.${role}`);

export function UiKitTab(props?: { onGenerateSlot?: (typeId: string) => void }) {
  const chosen = signal<Partial<Record<UiKitPickRole, string>>>({});
  const activeRole = signal<UiKitPickRole>("frame");
  const inspectorSections = signal<string[]>(["tokens"]);
  const title = signal("");
  const body = signal("");
  const primary = signal("");
  const secondary = signal("");
  const previewTab = signal<"primary" | "secondary">("primary");
  const liveInput = signal("");
  const liveSwitch = signal(true);
  const liveSlider = signal(65);
  const accentColor = signal(token("primary"));
  const studioWidth = signal<number | null>(null);
  const projectId = computed(() => uiKitProjectId() ?? currentProject()?.id ?? null);

  effect(() => {
    if (projectId() === null) return;
    chosen.set({}); activeRole.set("frame"); inspectorSections.set(["tokens"]); previewTab.set("primary");
    liveSwitch.set(true); liveSlider.set(65); accentColor.set(token("primary"));
    title.set(t("kit.sampleTitle")); body.set(t("kit.sampleBody"));
    primary.set(t("kit.samplePrimary")); secondary.set(t("kit.sampleSecondary")); liveInput.set(t("kit.sampleTitle"));
  });

  effect(() => {
    const pid = projectId();
    if (pid !== null && library().projectId === pid) syncUiKitProjectAssets(pid, library().assets);
  });

  const imageAssets = computed((): LibraryAsset[] => {
    const pid = projectId();
    return pid !== null && library().projectId === pid ? library().assets.filter((a) => a.kind === "image") : [];
  });
  const recipeOf = (assetId: string) => (projectId() ? (uiKitRecipes()[`${projectId()}:${assetId}`] ?? null) : null);
  const previewUrlOf = (asset: LibraryAsset) => {
    const pid = projectId() ?? "";
    return (pid ? dataUriFor(asset.id, pid) : "") || fullOf(asset) || thumbOf(asset) || (pid ? (uiKitUrls()[`${pid}:${asset.id}`] ?? "") : "");
  };
  const thumbUrlOf = (asset: LibraryAsset) => {
    const pid = projectId() ?? "";
    return thumbOf(asset) || (pid ? dataUriFor(asset.id, pid) : "");
  };

  const roleAssets = computed((): Record<UiKitPickRole, LibraryAsset[]> => {
    const grouped: Record<UiKitPickRole, LibraryAsset[]> = { frame: [], button: [], icon: [], logo: [], illustration: [], background: [] };
    for (const asset of imageAssets()) {
      const role = uiKitRole(recipeOf(asset.id)?.presetId);
      if (role !== "other" && role !== "mockup") grouped[role].push(asset);
    }
    return grouped;
  });

  const roleOptions = (role: UiKitPickRole) => {
    const matched = roleAssets()[role];
    const matchedIds = new Set(matched.map((a) => a.id));
    return [...matched, ...imageAssets().filter((a) => !matchedIds.has(a.id))];
  };

  const pick = (role: UiKitPickRole): LibraryAsset | null => {
    const pickedId = chosen()[role];
    if (pickedId === "none") return null;
    if (pickedId !== undefined) return imageAssets().find((a) => a.id === pickedId) ?? null;
    return roleAssets()[role][0] ?? null;
  };
  const selectedAssets = computed(() => UI_KIT_PICK_ROLES.map((r) => pick(r)).filter((a): a is LibraryAsset => a !== null));

  effect(() => {
    const pid = projectId();
    if (pid === null) return;
    const picked = selectedAssets();
    untracked(() => {
      for (const asset of picked) if (dataUriFor(asset.id, pid) === "") requestMediaBytes(pid, asset.id, asset.size, true);
    });
  });

  const triggerGenerateSlot = (role: UiKitPickRole) => {
    const typeId = TYPE_FOR_ROLE[role];
    if (props?.onGenerateSlot) return props.onGenerateSlot(typeId);
    if (screen() === "studio" || screen() === "explore") { viewerUiKitMode.set(false); chooseCatalogType(typeId); openStudio("create"); return; }
    openGeneratorForType(typeId);
  };

  const activeError = computed(() => uiKitExportError() || ((uiKitExportedPath() ? failureFor("uikit", uiKitExportedPath()) : null) ?? ""));
  const wide = () => (studioWidth() !== null ? studioWidth()! >= 820 : windowSize().width >= 820);
  const inputClass = () => `h-8 w-full border border-border/80 bg-input px-2.5 text-xs text-foreground hover:border-ring/70 ${round("control")} ${FOCUS} ${DISABLED}`;

  const leftPane = (scrollable: boolean) => {
    const role = activeRole();
    const current = pick(role);
    const thumb = current ? thumbUrlOf(current) : "";
    const items = [{ value: "none", title: t("common.none") }, ...roleOptions(role).map((a) => ({ value: a.id, title: a.name }))];

    const bodyContent = (
      <>
        {imageAssets().length === 0 ? (
          <View class="gap-3 py-1">
            <EmptyState icon="LayoutTemplate" text={t("kit.empty")} label="uikit-empty" />
            <View class="self-start">
              <ActionButton icon="Wand2" label={t("ux.rebuild.generateSlot")} accessibilityLabel="uikit-empty-generate" primary onPress={() => triggerGenerateSlot("frame")} />
            </View>
          </View>
        ) : (
          <>
            <View accessibilityLabel="uikit-role-tree" class="gap-1">
              {UI_KIT_PICK_ROLES.map((r) => {
                const isSelected = () => activeRole() === r;
                const assigned = () => pick(r) !== null;
                return (
                  <Button
                    selected={isSelected()}
                    onPress={() => activeRole.set(r)}
                    class={`h-9 w-full flex-row items-center gap-2.5 border px-2.5 ${
                      isSelected()
                        ? "border-primary/40 bg-primary/15 hover:bg-primary/20"
                        : "border-transparent hover:bg-accent/50"
                    } ${round("control")} ${FOCUS} ${DISABLED}`}
                  >
                    <Glyph name={ROLE_ICONS[r]} size={14} tone={isSelected() ? "primary" : "neutral"} />
                    <Text class={`min-w-0 flex-1 truncate text-xs ${isSelected() ? "font-semibold text-primary" : "text-foreground"}`}>
                      {roleLabel(r)}
                    </Text>
                    <Glyph name={assigned() ? "Check" : "Circle"} size={12} tone={assigned() ? "success" : "neutral"} />
                  </Button>
                );
              })}
            </View>
            <View class="gap-2.5 border-t border-border/60 pt-3">
              <View class="flex-row items-center justify-between gap-2">
                <Text class="min-w-0 flex-1 truncate text-xs font-semibold text-foreground">{roleLabel(role)}</Text>
                <ActionButton small primary icon="Wand2" label={t("ux.rebuild.generateSlot")} accessibilityLabel="uikit-generate-slot" onPress={() => triggerGenerateSlot(role)} />
              </View>
              <View class="flex-row items-center gap-2.5">
                <View class={`size-9 shrink-0 items-center justify-center overflow-hidden border border-border/80 bg-input ${round("control")}`}>
                  {thumb !== "" ? <Image accessibilityLabel={`uikit-thumb-${role}`} src={thumb} style={{ width: 36, height: 36, objectFit: "cover" }} /> : <Glyph name="Image" size={15} tone="neutral" />}
                </View>
                <View class="min-w-0 flex-1">
                  <Select
                    accessibilityLabel={`uikit-role-${role}`} value={current?.id ?? "none"} items={items}
                    onChange={(e) => { if (e.value !== null) chosen.set({ ...chosen(), [role]: e.value }); }}
                    popupClass={selectPopup()} itemClass={selectItem()}
                    trigger={<SelectTrigger compact value={current?.name ?? ""} placeholder={t("common.none")} />}
                  />
                </View>
              </View>
            </View>
          </>
        )}

        <Accordion multiple value={inspectorSections()} onChange={(e) => inspectorSections.set(e.value)} class="gap-2 border-t border-border/60 pt-3">
          <AccordionItem value="tokens" class={`overflow-hidden border border-border/70 ${round("control")}`}>
            <AccordionHeader level={3}>
              <AccordionTrigger accessibilityLabel="uikit-tokens-toggle" class={`w-full flex-row items-center gap-2 px-3 py-2 text-start hover:bg-accent/50 ${FOCUS}`}>
                <Glyph name={inspectorSections().includes("tokens") ? "ChevronDown" : "ChevronRight"} size={GLYPH_SIZE.badge} tone="neutral" />
                <Glyph name="Palette" size={GLYPH_SIZE.nav} tone="neutral" />
                <Text class="flex-1 text-xs font-medium text-foreground">{t("settings.theme")}</Text>
              </AccordionTrigger>
            </AccordionHeader>
            <AccordionPanel reveal accessibilityLabel={t("settings.theme")}>
              {inspectorSections().includes("tokens") ? (
                <View class="gap-2.5 border-t border-border/60 p-3" accessibilityLabel="uikit-tokens-body">
                  <ColorPicker value={accentColor()} onChange={(e) => accentColor.set(e.formatted)} class="gap-2.5">
                    <ColorArea accessibilityLabel="uikit-color-area" class="h-24 w-full" panelClass={round("control")} thumbClass="size-3.5 rounded-full border-2 border-white" />
                    <ColorSlider colorSpace="hsb" channel="hue" accessibilityLabel="uikit-color-hue" class="h-5 justify-center px-1.5" trackClass="h-2.5 rounded-full" thumbClass="size-4 rounded-full border-2 border-white" />
                    <View class="flex-row flex-wrap items-center gap-2">
                      {TOKEN_SWATCHES().map((hex) => (
                        <Button
                          accessibilityLabel={`uikit-swatch ${hex}`}
                          onPress={() => accentColor.set(hex)}
                          class={`size-7 items-center justify-center border hover:border-foreground/70 ${accentColor() === hex ? "border-foreground ring-1 ring-ring" : "border-border/80"} ${round("chip")} ${FOCUS}`}
                        >
                          <ColorSwatch color={hex} class={`size-5 ${round("chip")}`} />
                        </Button>
                      ))}
                    </View>
                    <ColorField
                      format="hex"
                      accessibilityLabel="uikit-color-field"
                      class={`h-8 w-full border border-border/80 bg-input px-2.5 font-mono text-xs text-foreground hover:border-ring/70 ${round("control")} ${FOCUS}`}
                    />
                  </ColorPicker>
                </View>
              ) : null}
            </AccordionPanel>
          </AccordionItem>
          <AccordionItem value="copy" class={`overflow-hidden border border-border/70 ${round("control")}`}>
            <AccordionHeader level={3}>
              <AccordionTrigger accessibilityLabel="uikit-sample-toggle" class={`w-full flex-row items-center gap-2 px-3 py-2 text-start hover:bg-accent/50 ${FOCUS}`}>
                <Glyph name={inspectorSections().includes("copy") ? "ChevronDown" : "ChevronRight"} size={GLYPH_SIZE.badge} tone="neutral" />
                <Glyph name="Settings" size={GLYPH_SIZE.nav} tone="neutral" />
                <Text class="flex-1 text-xs font-medium text-foreground">{t("asset.advanced")}</Text>
              </AccordionTrigger>
            </AccordionHeader>
            <AccordionPanel reveal accessibilityLabel={t("asset.advanced")}>
              {inspectorSections().includes("copy") ? (
                <View class="gap-2 border-t border-border/60 p-3" accessibilityLabel="uikit-sample-body">
                  <Input accessibilityLabel={t("kit.sampleTitle")} value={title()} maxLength={120} onChange={(e) => title.set(e.value.slice(0, 120))} class={inputClass()} placeholder={t("kit.sampleTitle")} />
                  <Input accessibilityLabel={t("kit.sampleBody")} multiline maxLength={400} value={body()} onChange={(e) => body.set(e.value.slice(0, 400))} class={`min-h-[60px] w-full border border-border/80 bg-input px-2.5 py-1.5 text-xs text-foreground hover:border-ring/70 ${round("control")} ${FOCUS}`} placeholder={t("kit.sampleBody")} />
                  <Input accessibilityLabel={t("kit.samplePrimary")} value={primary()} maxLength={40} onChange={(e) => primary.set(e.value.slice(0, 40))} class={inputClass()} placeholder={t("kit.samplePrimary")} />
                  <Input accessibilityLabel={t("kit.sampleSecondary")} value={secondary()} maxLength={40} onChange={(e) => secondary.set(e.value.slice(0, 40))} class={inputClass()} placeholder={t("kit.sampleSecondary")} />
                </View>
              ) : null}
            </AccordionPanel>
          </AccordionItem>
        </Accordion>
      </>
    );

    return (
      <View class={scrollable ? "min-h-0 flex-1 flex-col" : `overflow-hidden border border-border/70 bg-card/30 ${round("surface")}`}>
        <View class="shrink-0 flex-row items-center justify-between gap-2 border-b border-border/70 px-3.5 py-2.5">
          <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("ux.v2.studio.customize")}</Text>
          <View class="flex-row items-center gap-1.5">
            <ColorSwatch color={accentColor()} class={`size-4 border border-border/80 ${round("chip")}`} />
            <Text class="font-mono text-xs tabular-nums text-muted-foreground">{accentColor()}</Text>
          </View>
        </View>
        {scrollable ? (
          <Scroll class="min-h-0 flex-1 overflow-hidden" contentClass="gap-3.5 p-3.5">{bodyContent}</Scroll>
        ) : (
          <View class="gap-3.5 p-3.5">{bodyContent}</View>
        )}
        {activeError() ? <View class="shrink-0 px-3.5 pb-2"><ErrorBanner text={activeError()} label="uikit-export-error" compact /></View> : null}
        <View class="shrink-0 gap-2 border-t border-border/70 px-3.5 py-3">
          <Tip tip={uiKitExportedPath() === "" ? undefined : <HintBox text={uiKitExportedPath()} wide />} class="min-w-0">
            <Text accessibilityLabel="uikit-export-path" class={`line-clamp-2 min-w-0 text-xs ${uiKitExportedPath() ? "font-mono text-foreground" : "text-muted-foreground"}`}>{uiKitExportedPath() || t("kit.exportHint")}</Text>
          </Tip>
          <ActionToolbar accessibilityLabel="uikit-export-toolbar">
            <ActionToolbarGroup>
              {uiKitExportedPath() ? <ActionButton icon="FolderOpen" label={t("common.openFolder")} accessibilityLabel="uikit-open-folder" small onPress={() => openPath("uikit", uiKitExportedPath())} /> : null}
              <ActionButton
                icon={uiKitExporting() ? "Loader2" : "Download"}
                label={t("kit.export")}
                accessibilityLabel="uikit-export"
                primary
                small
                disabled={projectId() === null || selectedAssets().length === 0 || uiKitExporting()}
                onPress={() => {
                  const pid = projectId();
                  if (pid === null) return;
                  const rolesMap: Record<string, UiKitPickRole> = {};
                  const ids: string[] = [];
                  const seen = new Set<string>();
                  for (const role of UI_KIT_PICK_ROLES) {
                    const asset = pick(role);
                    if (!asset || seen.has(asset.id)) continue;
                    seen.add(asset.id);
                    ids.push(asset.id);
                    rolesMap[asset.id] = role;
                  }
                  exportUiKit(pid, ids, { roles: rolesMap, accentColor: accentColor() });
                }}
              />
            </ActionToolbarGroup>
          </ActionToolbar>
        </View>
      </View>
    );
  };

  const previewPane = (scrollable: boolean) => {
    const frameAsset = pick("frame");
    const frameUrl = frameAsset ? previewUrlOf(frameAsset) : "";
    const buttonAsset = pick("button");
    const buttonUrl = buttonAsset ? previewUrlOf(buttonAsset) : "";
    const bgUrl = pick("background") ? previewUrlOf(pick("background")!) : "";
    const mark = pick("logo") ?? pick("icon");
    const markUrl = mark ? previewUrlOf(mark) : "";
    const illusUrl = pick("illustration") ? previewUrlOf(pick("illustration")!) : "";

    const previewContent = (
      <>
        <SectionCard
          header="tinted"
          label="uikit-preview-card"
          title={title() || t("kit.sampleTitle")}
          icon="LayoutTemplate"
          tone="primary"
          action={<Badge text={previewTab() === "primary" ? primary() || t("kit.samplePrimary") : secondary() || t("kit.sampleSecondary")} tone={liveSwitch() ? "ok" : "neutral"} />}
        >
          {frameUrl !== "" ? (
            <View class="flex-row items-center gap-2 border-b border-border/60 bg-muted/25 px-3 py-2" accessibilityLabel="uikit-preview-frame">
              <Image src={frameUrl} style={{ width: 28, height: 28, objectFit: "cover" }} class={`shrink-0 ${round("chip")}`} />
              <Text class="text-xs font-medium text-muted-foreground">{roleLabel("frame")}:</Text>
              <Text class="min-w-0 flex-1 truncate text-xs text-foreground">{frameAsset!.name}</Text>
            </View>
          ) : null}
          {bgUrl !== "" ? (
            <View class="h-28 w-full overflow-hidden border-b border-border/60 bg-muted/20">
              <Image accessibilityLabel="uikit-preview-background" src={bgUrl} style={{ width: "100%", height: 112, objectFit: "cover" }} />
            </View>
          ) : null}
          <View class="gap-3.5 p-4">
            <View class="flex-row items-center gap-3">
              {markUrl !== "" ? (
                <Image accessibilityLabel="uikit-preview-mark" src={markUrl} style={{ width: 44, height: 44, objectFit: "contain" }} class={`shrink-0 ${round("control")}`} />
              ) : (
                <GlyphTile name="LayoutTemplate" tone="primary" small />
              )}
              <View class="min-w-0 flex-1 gap-0.5">
                <Text class="text-base font-semibold text-foreground">{title() || t("kit.sampleTitle")}</Text>
                <Text class="text-xs leading-relaxed text-muted-foreground">{body() || t("kit.sampleBody")}</Text>
              </View>
            </View>

            {illusUrl !== "" ? (
              <View class={`items-center justify-center overflow-hidden border border-border/60 bg-muted/20 p-2 ${round("card")}`}>
                <Image accessibilityLabel="uikit-preview-illustration" src={illusUrl} style={{ width: "100%", height: 140, objectFit: "contain" }} />
              </View>
            ) : null}

            <Tabs
              orientation="horizontal"
              accessibilityLabel="uikit-preview-tabs"
              class={`flex-row flex-nowrap items-center gap-1 border border-border/60 bg-muted/60 p-1 ${round("control")}`}
              indicatorClass={`inset-y-1 border border-border/80 bg-card ${round("chip")}`}
            >
              {(["primary", "secondary"] as const).map((tabId) => {
                const active = () => previewTab() === tabId;
                return (
                  <Tab
                    accessibilityLabel={`uikit-preview-tab-${tabId}`}
                    selected={active()}
                    onPress={() => previewTab.set(tabId)}
                    class={`min-w-0 flex-1 flex-row items-center justify-center whitespace-nowrap px-3 py-1.5 hover:bg-accent/50 ${round("chip")} ${FOCUS} ${DISABLED}`}
                  >
                    <Text class={`truncate whitespace-nowrap text-xs font-medium ${active() ? "text-foreground" : "text-muted-foreground"}`}>
                      {tabId === "primary" ? primary() || t("kit.samplePrimary") : secondary() || t("kit.sampleSecondary")}
                    </Text>
                  </Tab>
                );
              })}
            </Tabs>

            <Input
              accessibilityLabel="uikit-preview-input"
              value={liveInput()}
              placeholder={t("kit.sampleTitle")}
              onChange={(e) => liveInput.set(e.value)}
              class={inputClass()}
            />

            <View class="w-full">
              <Switch
                checked={liveSwitch()}
                onChange={(next) => liveSwitch.set(next)}
                label={primary() || t("kit.samplePrimary")}
                class="w-full flex-row items-center gap-2.5"
              />
            </View>

            <View class="w-full">
              <SliderField
                inline={false}
                accessibilityLabel="uikit-preview-slider"
                min={0}
                max={100}
                step={5}
                value={liveSlider()}
                formatValue={(val) => `${val}%`}
                onChange={(val) => liveSlider.set(val)}
                widthClass="w-full"
              />
            </View>

            <Progress
              accessibilityLabel="uikit-preview-progress"
              value={liveSlider()}
              trackClass="h-2 w-full overflow-hidden rounded-full bg-muted"
              indicatorClass="h-2 rounded-full"
              indicatorStyle={{ backgroundColor: accentColor() }}
            />

            <View class="flex-row flex-wrap items-center gap-2 border-t border-border/60 pt-3">
              <Button
                accessibilityLabel="uikit-preview-primary-btn"
                onPress={() => previewTab.set("primary")}
                class={`inline-flex h-8 flex-row items-center justify-center gap-1.5 px-3 text-xs font-medium text-primary-foreground hover:opacity-90 ${round("control")} ${FOCUS} ${DISABLED}`}
                style={{ backgroundColor: accentColor() }}
              >
                {buttonUrl !== "" ? <Image src={buttonUrl} style={{ width: 16, height: 16, objectFit: "cover" }} class={round("chip")} /> : null}
                <Text class="text-xs font-medium text-primary-foreground">{primary() || t("kit.samplePrimary")}</Text>
              </Button>
              <ActionButton small label={secondary() || t("kit.sampleSecondary")} onPress={() => previewTab.set("secondary")} />
              <ActionButton small disabled label={t("kit.sampleDisabled")} onPress={() => {}} />
            </View>

            <Text class="text-xs text-muted-foreground">{t("kit.statesHint")}</Text>
          </View>
        </SectionCard>

        <View accessibilityLabel="uikit-preview-roles">
          <View accessibilityLabel="uikit-roles-table" class={`w-full overflow-hidden border border-border/70 bg-card ${round("card")}`}>
            {UI_KIT_PICK_ROLES.map((role, index) => {
              const asset = () => pick(role);
              const url = () => (asset() ? previewUrlOf(asset()!) : "");
              const slice = () => (asset() ? recipeOf(asset()!.id)?.slice : undefined);
              const selectedRow = () => activeRole() === role;
              return (
                <Button
                  accessibilityLabel={`uikit-roles-row-${role}`}
                  onPress={() => activeRole.set(role)}
                  class={`w-full flex-row items-center justify-between gap-3 px-3 py-2 text-start hover:bg-accent/40 ${selectedRow() ? "bg-primary/10" : ""} ${index > 0 ? "border-t border-border/50" : ""} ${FOCUS}`}
                >
                  <View class="min-w-0 flex-1 flex-row items-center gap-2.5">
                    <View class={`size-7 shrink-0 items-center justify-center overflow-hidden border border-border/60 bg-muted/20 ${round("chip")}`}>
                      {asset() !== null && url() !== "" ? (
                        <Image accessibilityLabel={`uikit-role-preview-${role}`} src={url()} style={{ width: 28, height: 28, objectFit: "contain" }} />
                      ) : (
                        <Glyph name={ROLE_ICONS[role]} size={13} tone="neutral" />
                      )}
                    </View>
                    <Badge text={roleLabel(role)} tone={asset() ? "info" : "neutral"} />
                    <Tip tip={asset() ? fullTip(asset()!.name) : undefined} class="min-w-0 flex-1">
                      <Text class="min-w-0 truncate text-xs text-foreground">{asset()?.name ?? t("common.none")}</Text>
                    </Tip>
                  </View>
                  <View class="shrink-0 flex-row items-center gap-2">
                    {slice() ? (
                      <Text class="font-mono text-xs tabular-nums text-muted-foreground">{`${slice()!.top}/${slice()!.right}/${slice()!.bottom}/${slice()!.left}`}</Text>
                    ) : null}
                    <Badge text={t(asset() ? "common.ready" : "common.none")} tone={asset() ? "ok" : "neutral"} />
                  </View>
                </Button>
              );
            })}
          </View>
        </View>
      </>
    );

    return (
      <View class={scrollable ? "min-h-0 min-w-0 flex-1 flex-col" : `overflow-hidden border border-border/70 bg-card/30 ${round("surface")}`}>
        <View class="shrink-0 flex-row items-center justify-between gap-2 border-b border-border/70 px-4 py-2.5">
          <Text class="text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("ux.rebuild.livePreview")}</Text>
          <Badge text={`${selectedAssets().length}/${UI_KIT_PICK_ROLES.length}`} tone={selectedAssets().length > 0 ? "info" : "neutral"} />
        </View>
        <View accessibilityLabel="uikit-preview-native" class={scrollable ? "min-h-0 min-w-0 flex-1 overflow-hidden bg-background" : "bg-background"}>
          {scrollable ? (
            <Scroll class="min-h-0 flex-1 overflow-hidden" contentClass="gap-4 p-4">{previewContent}</Scroll>
          ) : (
            <View class="gap-4 p-4">{previewContent}</View>
          )}
        </View>
      </View>
    );
  };

  return (
    <View class="min-h-0 flex-1 flex-col" onLayout={(e) => studioWidth.set(e.bounds.size.width)}>
      <View class="shrink-0 flex-row flex-wrap items-center justify-between gap-2 border-b border-border/70 bg-card/40 px-4 py-2.5" accessibilityLabel="uikit-explainer">
        <View class="min-w-0 flex-1 flex-row items-center gap-2.5">
          <GlyphTile name="LayoutTemplate" tone="primary" small />
          <View class="min-w-0 flex-1 gap-0.5">
            <Text class="text-xs font-semibold text-foreground">{t("kit.title")}</Text>
            <Text class="text-xs text-muted-foreground">{t("kit.hint")}</Text>
          </View>
        </View>
        <Badge text={`${selectedAssets().length}/${UI_KIT_PICK_ROLES.length}`} tone={selectedAssets().length > 0 ? "info" : "neutral"} />
      </View>
      {wide() ? (
        <ResizablePanelGroup
          axis="horizontal"
          accessibilityLabel="uikit-split"
          handleAccessibilityLabel={t("kit.title")}
          handleClass="w-px bg-border/80 hover:bg-primary/60"
          handleThumbClass="h-8 w-[3px] rounded-full bg-muted-foreground/60"
          class="min-h-0 min-w-0 flex-1"
        >
          <ResizablePanel size={330} minSize={280} maxSize={420} class="min-h-0 min-w-0 border-r border-border/70">
            {leftPane(true)}
          </ResizablePanel>
          <ResizablePanel minSize={340} class="min-h-0 min-w-0 flex-1">
            {previewPane(true)}
          </ResizablePanel>
        </ResizablePanelGroup>
      ) : (
        <Scroll class="min-h-0 flex-1 overflow-hidden" contentClass="gap-4 p-3">
          {leftPane(false)}
          {previewPane(false)}
        </Scroll>
      )}
    </View>
  );
}

export function AssetStudioDialog() {
  let closeButton: ViewRef | undefined;
  cleanup(() => {
    closeButton = undefined;
  });
  effect(() => { if (studioOpen() && workflowEngine() === "loading") untracked(() => refreshWorkflows()); });
  effect(() => { if (!studioOpen()) closeButton = undefined; });
  const activeProjectName = computed(() => {
    const id = uiKitProjectId() ?? currentProject()?.id ?? null;
    return id ? (snapshot().projects.find((p) => p.id === id)?.name ?? "") : "";
  });

  return (
    <DialogShell
      open={studioOpen()} animation="fade"
      testID="generate-dialog"
      label="generate-dialog"
      width={Math.max(320, Math.min(windowSize().width - 48, 1200))} fillHeight backdropOpacity={0.7}
      card={`flex-col overflow-hidden border border-border bg-card text-card-foreground ${round("surface")}`}
      activeWhen={() => studioOpen()} backdropTestID="generate-backdrop"
      onOpen={() => closeButton?.focus()} onClose={closeStudio}
    >
      {studioOpen() ? (
        <>
          <View class="shrink-0 flex-row items-center gap-3 border-b border-border/80 px-5 py-3">
            <View class="min-w-0 flex-1 flex-row items-center gap-3">
              <GlyphTile name="Wand2" tone="primary" />
              <View class="min-w-0 flex-1 gap-0.5">
                <View class="flex-row items-center gap-2">
                  <Text class="shrink-0 text-base font-semibold tracking-tight text-foreground">{t("asset.generator")}</Text>
                  {activeProjectName() ? <Badge text={activeProjectName()} tone="neutral" /> : null}
                </View>
                <Text class="line-clamp-1 text-xs text-muted-foreground">{t("ux.rebuild.generateSubtitle")}</Text>
              </View>
            </View>
            <IconButton icon="X" label="generate-close" hint={t("common.close")} size={GLYPH_SIZE.action} onPress={closeStudio} ref={(node) => { closeButton = node; }} />
          </View>
          <GenerateComposer />
        </>
      ) : null}
    </DialogShell>
  );
}
