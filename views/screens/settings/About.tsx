import adaLogo from "../../assets/identity/icon.png";
// About: the version this build is and who made it. Updates is backed by NSH's native updater
// (`nsh/updater`): the installed shell version, the version the feed publishes, the state of the
// check, the button that runs it, the download's progress and the install actions. A newer version
// downloads automatically when the app can replace itself and installs on quit; Install and restart
// replaces it now, and Open release opens its page through the same https launcher as the other
// links. The remaining links are presses that open their page outside the app, as the legacy
// `api.openExternal` rows do.
import { effect, host, Image, platform, Text, View, openUrl } from "nsh";
import type { AppUpdate } from "nsh/updater";
import { Avatar, Link, Progress } from "nsh/base";
import { CREATOR_AVATARS } from "../../assets/creators";
import { aboutTab, settingStr, t } from "../../store";
import { Debug } from "./Debug";
import { SegmentedTabs } from "../../ui/inputs";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import type { IconName } from "../../icons";
import { ActionButton, DISABLED, FOCUS, fmt, round } from "../../ui/kit";
import { Badge, CollapsibleSection, ErrorBanner, Fact, Row, SectionCard, Stat } from "../../ui/surfaces";
import { appImageAvailable, checkForUpdates, forgetUpdateCheck, installedVersion, installAndRestartUpdate, openRelease, retryUpdate, updateChecking, updateState, updateTarget, type UpdateState } from "../../updates";

/** Licence attribution for the projects this app derives from or ported code from; not a dependency list. */
const CREDITS: readonly { name: string; license: string; repo?: string; url?: string }[] = [
  { name: "Harness for REA", license: "MIT", repo: "protonspy/harness-for-rea", url: "https://github.com/protonspy/harness-for-rea" },
  { name: "OpenChamber", license: "MIT", repo: "openchamber/openchamber", url: "https://github.com/openchamber/openchamber" },
  { name: "REA", license: "MIT", repo: "morluto/rea", url: "https://github.com/morluto/rea" },
  { name: "ida-pro-mcp", license: "MIT", repo: "mrexodia/ida-pro-mcp", url: "https://github.com/mrexodia/ida-pro-mcp" },
  { name: "Craft Anything", license: "Apache-2.0", repo: "storytold/craft-anything", url: "https://github.com/storytold/craft-anything" },
] as const;

/** The legacy's own links, with the glyph each row carries. */
const LINKS: readonly { label: string; url: string; icon: IconName }[] = [
  { label: "abEula", url: "https://github.com/darkplace/ADA/blob/beta/docs/EULA.md", icon: "FileText" },
  { label: "abRepo", url: "https://github.com/darkplace/ADA", icon: "Code" },
  { label: "abBug", url: "https://github.com/darkplace/ADA/issues/new", icon: "Bug" },
  { label: "abPr", url: "https://github.com/darkplace/ADA/compare", icon: "GitPullRequest" },
] as const;

/**
 * Opens a link outside the app through the shell's https-only launcher; when the shell channel is
 * unavailable, the view's own openUrl capability is the fallback. A refusal leaves the page as is.
 */
function openLink(url: string): void {
  if (!/^https:\/\//i.test(url)) return;
  try {
    host.post("ada.shell.openUrl", { url });
    return;
  } catch {
    void openUrl(url).catch(() => undefined);
  }
}

/**
 * A link row: the glyph of what it opens, its name and the mark that it leaves the app. The whole
 * row is the link, so nothing here is a URL to read and copy.
 */
function LinkRow(props: { icon: IconName; label: string; url: string }) {
  return (
    <Link
      href={props.url}
      openWith="app"
      onOpen={() => openLink(props.url)}
      accessibilityLabel={`${props.label} ${props.url}`}
      class={`min-w-0 flex-row items-center gap-3 border-b border-border/60 px-4 py-3 hover:bg-accent ${FOCUS} ${DISABLED}`}
    >
      <Glyph name={props.icon} size={GLYPH_SIZE.action} tone="neutral" />
      <Text class="line-clamp-1 min-w-0 flex-1 text-sm text-foreground">{props.label}</Text>
      <Glyph name="ExternalLink" size={GLYPH_SIZE.badge} tone="neutral" />
    </Link>
  );
}

/** A named link of the developers and the support card: the name, optional avatar, then the way out. */
function LinkFact(props: { name: string; url: string; icon?: IconName; avatar?: string }) {
  const linkButton = (
    <Link
      href={props.url}
      openWith="app"
      onOpen={() => openLink(props.url)}
      accessibilityLabel={`${props.name} ${props.url}`}
      class={`flex-row items-center gap-1.5 border border-border px-3 py-1.5 hover:bg-accent ${round("control")} ${FOCUS} ${DISABLED}`}
    >
      {props.icon === undefined ? null : <Glyph name={props.icon} size={GLYPH_SIZE.badge} tone="neutral" />}
      <Text class="text-xs text-primary">GitHub</Text>
      <Glyph name="ExternalLink" size={GLYPH_SIZE.badge} tone="neutral" />
    </Link>
  );
  if (props.avatar !== undefined) {
    return (
      <View class="flex-row items-center gap-3 border-b border-border/60 px-4 py-2.5">
        <Avatar
          src={props.avatar}
          name={props.name}
          accessibilityLabel=""
          class={`size-8 shrink-0 ${round("card")}`}
          imageClass={`size-8 ${round("card")}`}
        />
        <Text class="min-w-0 flex-1 text-sm font-medium text-foreground">{props.name}</Text>
        {linkButton}
      </View>
    );
  }
  return <Row label={props.name}>{linkButton}</Row>;
}

/** The update channel: only Beta exists; a legacy stable value is treated as Beta. */
function channelName(): string {
  return t("settings.update.beta");
}

/** The platform NSH reports for this run, not a fixed Linux label. */
function platformLabel(): string {
  switch (platform.os) {
    case "macos":
      return "macOS · Aqua";
    case "linux":
      return "Linux · X11";
    case "windows":
      return "Windows";
    case "web":
      return "Web";
    case "ios":
      return "iOS";
    case "android":
      return "Android";
    default:
      return platform.name;
  }
}

/** A version with its `v`, as the legacy card writes it; an em dash when there is none. */
function displayVersion(version: string): string {
  const value = version.trim();
  if (value === "") return "—";
  return /^[vV]/.test(value) ? value : `v${value}`;
}

/** The status word of the current state, or "Not checked" before any check has landed. */
function updateStatus(now: UpdateState): string {
  switch (now.kind) {
    case "checking":
      return t("settings.checking");
    case "latest":
      return t("update.status.latest");
    case "available":
      return t("update.status.available");
    case "downloading":
      return t("update.status.downloading");
    case "ready":
      return t("update.status.ready");
    case "installing":
      return now.restart ? t("update.status.installing") : t("update.status.ready");
    case "error":
      return t("update.status.error");
    default:
      return t("settings.updateNotChecked");
  }
}

/** The version the feed publishes for the current state, when it names one. */
function latestVersion(now: UpdateState): string {
  switch (now.kind) {
    case "latest":
      return now.version;
    case "available":
    case "downloading":
    case "ready":
    case "installing":
      return now.update.version;
    case "error":
      return now.update?.version ?? "";
    default:
      return "";
  }
}

/**
 * Updates: the installed shell version, the channel, the state of the last check and the version
 * the feed publishes. Check now runs a manual check that reports checking, latest, available or
 * the shell's reason. A newer version with `canInstall` downloads automatically with its progress
 * (`downloadUpdate`, verified by NSH) and stages install on quit (`installOnQuit`); About offers
 * Install and restart (`installAndRestart`) while an update is staged and Open release always for
 * the update's page. On a Linux AppImage the host replaces the running file when Install and
 * restart is pressed, with progress and Retry on failure. A failed download or install keeps
 * Retry. When the app can replace itself by neither path, nothing downloads and About shows the
 * release page instead.
 */
function UpdatesTab() {
  const stage = (): UpdateState => updateState();
  const target = (): AppUpdate | null => updateTarget(stage());
  const isUpdatePresent = (): boolean => {
    const kind = stage().kind;
    return kind === "available" || kind === "downloading" || kind === "ready" || kind === "installing";
  };
  const busy = (): boolean => {
    const kind = stage().kind;
    return kind === "checking" || kind === "downloading" || kind === "ready" || kind === "installing";
  };
  const percent = (): number | null => {
    const now = stage();
    if (now.kind !== "downloading" || now.total === null || now.total <= 0) return null;
    return Math.min(100, Math.max(0, Math.round((now.received / now.total) * 100)));
  };
  const canInstall = (): boolean => {
    const update = target();
    return update !== null && (update.canInstall || appImageAvailable());
  };
  const canRestart = (): boolean => {
    const now = stage();
    const update = updateTarget(now);
    if (update === null) return false;
    if (!update.canInstall) {
      if (!appImageAvailable()) return false;
      return now.kind === "available" || now.kind === "error";
    }
    return now.kind === "ready" || (now.kind === "installing" && !now.restart);
  };
  const canRetry = (): boolean => {
    const now = stage();
    return now.kind === "error" && now.update !== null && (now.update.canInstall || appImageAvailable());
  };
  const reason = (): string => {
    const now = stage();
    if (now.kind !== "error") return "";
    if (now.reason !== "") return now.reason;
    if (now.phase === "download") return t("update.error.download");
    if (now.phase === "install") return t("update.error.install");
    return t("update.error.check");
  };
  const showsProgress = (): boolean => {
    const kind = stage().kind;
    return kind === "checking" || kind === "downloading";
  };
  const onQuitStaged = (): boolean => {
    const now = stage();
    return now.kind === "ready" || (now.kind === "installing" && !now.restart);
  };
  const restarting = (): boolean => {
    const now = stage();
    return now.kind === "installing" && now.restart;
  };
  return (
    <View class="min-w-0 gap-4">
      <View class="flex-row flex-wrap gap-2">
        <Stat label={t("settings.version")} value={installedVersion()} />
        <Stat label={t("settings.updateChannel")} value={channelName()} />
        <Stat label={t("settings.status")} value={updateStatus(stage())} warn={stage().kind === "error"} />
        <Stat label={t("settings.updateLatest")} value={displayVersion(latestVersion(stage()))} />
      </View>
      <SectionCard title={t("settings.updates")} icon="loader">
        <View class="flex-row flex-wrap items-center gap-2 border-b border-border/60 px-4 py-3" accessibilityLabel="updates-actions">
          <ActionButton
            icon={updateChecking() ? "Loader2" : "RefreshCw"}
            label={updateChecking() ? t("settings.checking") : t("settings.checkNow")}
            accessibilityLabel="updates-check"
            disabled={busy()}
            onPress={checkForUpdates}
          />
          {isUpdatePresent() ? <Badge text={`${t("update.status.available")} ${displayVersion(target()?.version ?? "")}`} tone="info" icon="Download" /> : null}
          {stage().kind === "latest" ? <Badge text={t("update.status.latest")} tone="ok" icon="Check" /> : null}
          {stage().kind === "error" ? <Badge text={t("update.status.error")} tone="bad" /> : null}
          {canInstall() ? (
            <ActionButton
              primary
              icon="Download"
              label={t("settings.updateInstallRestart")}
              accessibilityLabel="updates-install-restart"
              disabled={!canRestart()}
              onPress={installAndRestartUpdate}
            />
          ) : null}
          {canRetry() ? (
            <ActionButton
              icon="RefreshCw"
              label={t("update.retry")}
              accessibilityLabel="updates-retry"
              onPress={retryUpdate}
            />
          ) : null}
          {target() === null ? null : (
            <ActionButton
              small
              icon="ExternalLink"
              label={t("settings.updateOpenRelease")}
              accessibilityLabel="updates-open-release"
              onPress={openRelease}
            />
          )}
        </View>
        {showsProgress() ? (
          <View class="gap-2 px-4 py-3" accessibilityLabel="updates-progress">
            <Progress
              value={percent() ?? undefined}
              indeterminate={percent() === null}
              accessibilityLabel={stage().kind === "downloading" ? t("update.status.downloading") : t("settings.checking")}
              trackClass="h-1.5 rounded-full bg-muted"
              indicatorClass={percent() === null ? "h-1.5 w-1/3 rounded-full bg-primary" : "h-1.5 rounded-full bg-primary"}
            />
            <Text class="text-xs text-muted-foreground">
              {stage().kind === "downloading"
                ? percent() === null
                  ? t("update.downloading")
                  : fmt(t("update.downloadPercent"), { percent: percent() ?? 0 })
                : t("settings.checking")}
            </Text>
          </View>
        ) : null}
        {onQuitStaged() ? (
          <View class="px-4 py-3"><Text class="text-xs text-muted-foreground">{t("update.hint.onQuit")}</Text></View>
        ) : null}
        {restarting() ? (
          <View class="px-4 py-3"><Text class="text-xs text-muted-foreground">{t("update.hint.restarting")}</Text></View>
        ) : null}
        {target() !== null && target()!.canInstall === false && !appImageAvailable() ? (
          <View class="px-4 py-3"><Text class="text-xs text-muted-foreground">{t("update.hint.release")}</Text></View>
        ) : null}
        {stage().kind === "error" ? <View class="px-4 py-3"><ErrorBanner label="updates-error" text={reason()} /></View> : null}
      </SectionCard>
    </View>
  );
}

/** The channel the stored answer was asked on; another one makes it stale. */
let answeredOn: string | null = null;

export function About(props: { initialDiagnosticsOpen?: boolean }) {
  const tab = aboutTab;
  // An answer belongs to the channel it was asked on: a stored one describes another feed.
  effect(() => {
    // Legacy `stable` values are the same Beta channel now.
    const stored = settingStr("updateChannel");
    const current = stored === "stable" ? "beta" : stored;
    if (answeredOn === null) answeredOn = current;
    else if (answeredOn !== current) {
      answeredOn = current;
      forgetUpdateCheck();
    }
  });
  return (
    <View class="min-w-0 gap-4" accessibilityLabel="section-about">
      <SegmentedTabs
        value={tab()}
        onChange={(next) => tab.set(next)}
        options={[
          { value: "info", label: t("settings.about") },
          { value: "credits", label: t("settings.credits") },
          { value: "updates", label: t("settings.updates") },
        ]}
      />
      {tab() === "info" ? (
        <View class="min-w-0 gap-4">
          <View class="flex-row flex-wrap gap-2">
            <Stat label={t("settings.version")} value={installedVersion()} />
            <Stat label={t("settings.updateChannel")} value={channelName()} />
            <Stat label={t("settings.platform")} value={platformLabel()} />
          </View>
          <SectionCard title="ADA" icon="info">
            <View class="gap-2 px-4 pb-3">
              <Image src={adaLogo} accessibilityLabel="ADA" class="size-22 rounded-full" />
              <Text class="text-xs text-muted-foreground">{t("pipeline.aboutIntro")}</Text>
            </View>
            <Fact label={t("settings.license")} value="MIT · © 2027 lukemotion" />
            {LINKS.map((link) => (
              <LinkRow icon={link.icon} label={t(link.label)} url={link.url} />
            ))}
          </SectionCard>
          <SectionCard title={t("settings.creator")} icon="puzzle">
            <LinkFact name="lukemotion" url="https://github.com/darkplace" icon="Code" avatar={CREATOR_AVATARS.lukemotion} />
          </SectionCard>
          <SectionCard title={t("settings.support")} icon="shield">
            <Row label="Ko-fi" help={t("settings.supportHint")}>
              <Link
                href="https://ko-fi.com/lukemotion"
                openWith="app"
                onOpen={() => openLink("https://ko-fi.com/lukemotion")}
                accessibilityLabel={`Ko-fi https://ko-fi.com/lukemotion`}
                class={`flex-row items-center gap-1.5 border border-border px-3 py-1.5 hover:bg-accent ${round("control")} ${FOCUS} ${DISABLED}`}
              >
                <Glyph name="Heart" size={GLYPH_SIZE.badge} tone="rose" />
                <Text class="text-xs text-primary">Ko-fi</Text>
                <Glyph name="ExternalLink" size={GLYPH_SIZE.badge} tone="neutral" />
              </Link>
            </Row>
          </SectionCard>
          <CollapsibleSection
            title={t("secDebug")}
            icon="Bug"
            info={t("ux.hint.aboutDiagnostics")}
            defaultOpen={props.initialDiagnosticsOpen === true}
            label="about-diagnostics"
            triggerLabel="about-diagnostics-toggle"
            contentClass="border-t border-border/60"
          >
            <Debug embedded />
          </CollapsibleSection>
        </View>
      ) : null}
      {tab() === "credits" ? (
        <SectionCard title={t("settings.credits")} icon="boxes">
          {CREDITS.map((credit) => {
            const repo = credit.repo;
            const url = credit.url;
            return (
              <Row label={credit.name} help={credit.license}>
                {repo !== undefined && url !== undefined ? (
                  <Link
                    href={url}
                    openWith="app"
                    onOpen={() => openLink(url)}
                    accessibilityLabel={`${repo} ${url}`}
                    class={`flex-row items-center gap-1.5 border border-border px-3 py-1.5 hover:bg-accent ${round("control")} ${FOCUS} ${DISABLED}`}
                  >
                    <Glyph name="ExternalLink" size={GLYPH_SIZE.badge} tone="neutral" />
                    <Text class="text-xs text-primary">{repo}</Text>
                  </Link>
                ) : null}
              </Row>
            );
          })}
        </SectionCard>
      ) : null}
      {tab() === "updates" ? <UpdatesTab /> : null}
    </View>
  );
}
