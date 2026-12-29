import { Image, Text, View } from "nsh";
import { Button } from "nsh/base";
import { GLYPH_SIZE, Glyph } from "../glyph";
import type { IconName } from "../icons";
import {
  type LibraryAsset,
  library,
  mediaOpBusy,
  mediaOpError,
  mediaReadOf,
  openViewerAsset,
  posterOf,
  removeMedia,
  thumbOf,
  uploadMedia,
} from "../library";
import { t } from "../store";
import { openUiKit } from "../ui-kit";
import { ActionButton, DISABLED, FOCUS, IconButton, round } from "../ui/kit";
import { Count, ErrorBanner, SectionCard } from "../ui/surfaces";

const SHOWN = 8;

function kindIcon(kind: string): IconName {
  if (kind === "audio") return "FileAudio";
  if (kind === "video") return "FileVideo";
  if (kind === "model") return "Box";
  return "Paperclip";
}

function MediaTile(props: { projectId: string; asset: LibraryAsset }) {
  const a = () => props.asset;
  // Never pass a raw path on disk to <Image> or <Video>: `nsh` denies `fs.read`.
  const thumb = () => thumbOf(a());
  const poster = () => posterOf(a());
  const readState = () => mediaReadOf(a().id, props.projectId);
  return (
    <View
      class={`relative min-w-20 flex-1 overflow-hidden border border-border/60 bg-muted/30 ${round("card")}`}
      style={{ minWidth: 88, maxWidth: 144, height: 88 }}
    >
      <Button
        accessibilityLabel={`${t("common.open")}: ${a().name}`}
        onPress={() => openViewerAsset(a().id)}
        class={`h-full w-full items-center justify-center hover:bg-accent/40 ${FOCUS} ${DISABLED}`}
      >
        {a().kind === "image" ? (
          thumb() !== "" ? (
            <Image src={thumb()} class="h-full w-full" style={{ objectFit: "cover" }} />
          ) : (
            <View class="items-center justify-center gap-1" accessibilityLabel={`project-media-placeholder ${a().id}`}>
              <Glyph name={readState() === "loading" ? "Loader2" : "Images"} size={18} tone="neutral" />
              {readState() === "loading" ? (
                <Text class="text-xs text-muted-foreground">{t("tui.loading")}</Text>
              ) : null}
            </View>
          )
        ) : a().kind === "video" ? (
          poster() !== "" ? (
            <View class="relative h-full w-full items-center justify-center">
              <Image src={poster()} class="h-full w-full" style={{ objectFit: "cover" }} />
              <View class="absolute size-7 items-center justify-center rounded-full bg-black/55">
                <Glyph name="Play" size={13} color="foreground" />
              </View>
            </View>
          ) : (
            <View class="items-center justify-center">
              <Glyph name="FileVideo" size={18} tone="neutral" />
            </View>
          )
        ) : (
          <View class="items-center justify-center">
            <Glyph name={kindIcon(a().kind)} size={18} tone="neutral" />
          </View>
        )}
      </Button>
      <View class="absolute top-1 end-1">
        <IconButton
          icon="Trash2"
          label={`project-media-remove ${a().id}`}
          hint={t("common.delete")}
          size={GLYPH_SIZE.action}
          tone="destructive"
          disabled={mediaOpBusy()}
          onPress={() => removeMedia(props.projectId, a().id)}
        />
      </View>
      <View class="bg-background/80 px-1.5 py-0.5" style={{ position: "absolute", left: 0, right: 0, bottom: 0 }}>
        <Text class="line-clamp-1 text-xs text-foreground">{a().name}</Text>
      </View>
    </View>
  );
}

/**
 * Project media contact sheet (up to 8 assets from `library()`). When empty, stays a compact
 * single-row card with direct Add files / UI kit actions rather than an oversized empty block.
 */
export function ProjectMedia(props: { projectId: string }) {
  const assets = (): LibraryAsset[] =>
    library().projectId === props.projectId ? library().assets : [];
  const shown = (): LibraryAsset[] => assets().slice(0, SHOWN);

  return (
    <View class="min-w-0">
      {assets().length === 0 ? (
        <View
          accessibilityLabel="project-media"
          class={`gap-2 border border-border/80 bg-card px-3.5 py-2.5 ${round("card")}`}
        >
          <View class="flex-row flex-wrap items-center justify-between gap-2">
            <View class="flex-row items-center gap-2">
              <Glyph name="Images" size={GLYPH_SIZE.action} tone="neutral" />
              <Text class="text-sm font-medium text-foreground">{t("project.media")}</Text>
              <Count icon="Images" text="0" label="project-media-count" />
            </View>
            <View class="flex-row flex-wrap items-center gap-1.5">
              <ActionButton
                small
                icon="Plus"
                label={t("builder.mediaAdd")}
                accessibilityLabel="project-media-add"
                disabled={mediaOpBusy()}
                onPress={() => uploadMedia(props.projectId)}
              />
              <ActionButton
                small
                icon="LayoutTemplate"
                label={t("kit.title")}
                accessibilityLabel="project-media-uikit"
                onPress={() => openUiKit(props.projectId)}
              />
            </View>
          </View>
          <Text class="line-clamp-1 text-xs text-muted-foreground" accessibilityLabel="project-media-empty">
            {t("project.mediaEmpty")}
          </Text>
          {mediaOpError() === null ? null : (
            <ErrorBanner label="project-media-error" text={mediaOpError() ?? ""} compact />
          )}
        </View>
      ) : (
        <SectionCard
          header="plain"
          label="project-media"
          title={t("project.media")}
          icon="Images"
          tone="violet"
          action={
            <View class="flex-row flex-wrap items-center gap-1">
              <Count icon="Images" text={String(assets().length)} label="project-media-count" />
              <IconButton
                icon="LayoutTemplate"
                label="project-media-uikit"
                hint={t("kit.title")}
                size={GLYPH_SIZE.action}
                onPress={() => openUiKit(props.projectId)}
              />
              <IconButton
                icon="Images"
                label="project-media-viewer"
                hint={t("viewer.open")}
                size={GLYPH_SIZE.action}
                onPress={() => openViewerAsset()}
              />
              <IconButton
                icon="Plus"
                label="project-media-add"
                hint={t("builder.mediaAdd")}
                size={GLYPH_SIZE.action}
                disabled={mediaOpBusy()}
                onPress={() => uploadMedia(props.projectId)}
              />
            </View>
          }
        >
          <View class="gap-2 p-3">
            <View class="flex-row flex-wrap gap-2" accessibilityLabel="project-media-grid">
              {shown().map((asset) => (
                <MediaTile projectId={props.projectId} asset={asset} />
              ))}
            </View>
            {assets().length > SHOWN ? (
              <Text class="text-xs text-muted-foreground">
                {t("project.mediaMore").replace("{count}", String(assets().length - SHOWN))}
              </Text>
            ) : null}
            {mediaOpError() === null ? null : (
              <ErrorBanner label="project-media-error" text={mediaOpError() ?? ""} compact />
            )}
          </View>
        </SectionCard>
      )}
    </View>
  );
}
