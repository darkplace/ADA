// Shared credential marks: the non-secret source, the rejected state and its fix, always explained
// through a native `Tip` (`nsh/base` Tooltip wrapped by the kit). Composed from kit/surfaces
// primitives; no new widget and never a credential value.
import { Text, View } from "nsh";
import {
  credentialInPlaceMessage,
  credentialSourceText,
  credentialStatusTip,
  providerCredentialRejected,
  t,
} from "../store";
import type { Provider } from "../types";
import { fullTip, Tip } from "./kit";
import { Badge, TonePanel } from "./surfaces";

/** The localized source label as a word badge, described in its Tip with source and state. */
export function CredentialSourceBadge(props: { provider: () => Provider; label?: string; showNone?: boolean }) {
  const p = () => props.provider();
  const text = (): string => {
    const source = credentialSourceText(p().credentialSource);
    if (source !== "") return source;
    return props.showNone === true ? t("credentials.source.none") : "";
  };
  if (text() === "") return null;
  const tip = (): string => credentialStatusTip(p());
  return (
    <Tip tip={fullTip(tip())}>
      <Badge
        tone="neutral"
        text={text()}
        label={props.label ?? `credential-source ${p().id}`}
        truncate
      />
    </Tip>
  );
}

/** The rejected state as a warning word badge; its Tip names the source and the fix. */
export function CredentialRejectedBadge(props: { provider: () => Provider; label?: string }) {
  const p = () => props.provider();
  if (!providerCredentialRejected(p())) return null;
  return (
    <Tip tip={fullTip(credentialStatusTip(p()) || t("providers.rejectedHint"))}>
      <Badge
        tone="warning"
        icon="CircleAlert"
        text={t("credentials.state.rejected")}
        label={props.label ?? `credential-rejected ${p().id}`}
      />
    </Tip>
  );
}

/** Both marks beside a provider: source and, when rejected, the rejected state. */
export function CredentialBadges(props: { provider: () => Provider; labelPrefix?: string }) {
  const p = () => props.provider();
  const prefix = props.labelPrefix ?? `credential ${p().id}`;
  return (
    <View class="min-w-0 flex-row flex-wrap items-center gap-1">
      <CredentialSourceBadge provider={props.provider} label={`${prefix} source`} />
      <CredentialRejectedBadge provider={props.provider} label={`${prefix} rejected`} />
    </View>
  );
}

/** The rejected credential panel: names the source/fix and the concrete actions, never a value. */
export function CredentialRejectionPanel(props: { provider: () => Provider; label?: string }) {
  const p = () => props.provider();
  if (!providerCredentialRejected(p())) return null;
  return (
    <TonePanel
      tone="warning"
      icon="TriangleAlert"
      label={props.label ?? `credential-rejected-panel ${p().id}`}
    >
      <View class="min-w-0 gap-1">
        <Text class="text-sm text-foreground">{credentialInPlaceMessage(p()) || t("providers.rejectedHint")}</Text>
      </View>
    </TonePanel>
  );
}
