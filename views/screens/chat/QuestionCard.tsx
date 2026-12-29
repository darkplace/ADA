import { Text, View, signal } from "nsh";
import { Input, NumberInput, Radio, RadioGroup } from "nsh/base";
import { answerQuestion, type QuestionItem } from "../../chat";
import { GLYPH_SIZE, Glyph, type GlyphTone } from "../../glyph";
import { t } from "../../store";
import type { Answer } from "../../types";
import { ActionButton, DISABLED, FOCUS, round } from "../../ui/kit";
import { Badge, TonePanel } from "../../ui/surfaces";

/*
  A question an agent asked, with the input its kind calls for (legacy `QuestionCard.tsx:19-104`).
  The card is composed as the legacy's `Card` has it — header, body and footer, each with its rule —
  because `nsh/base` carries no card; `Badge` and `TonePanel` are the kit's (`ui/surfaces.tsx`), and
  the prompt keeps its line breaks one `Text` per line, since the engine has no whitespace class.
*/

/** The text of each question's input, by question id. Its default fills it when the kind has one. */
const values = signal<Record<string, string>>({});
/** What went wrong with each question's answer, by question id. */
const errors = signal<Record<string, string>>({});
/** The questions whose answer is on its way, by question id. */
const sending = signal<Record<string, boolean>>({});

/** An answer as the person reads it: the word of a yes/no, the number or the text as it is. */
const show = (answer: Answer): string =>
  typeof answer === "boolean" ? (answer ? t("chat.yes") : t("chat.no")) : String(answer);

/** The tone of an answer that settled the question: the person's and the orchestrator's count, a default is quiet. */
const ANSWER_TONE = { settled: "border-success/30 bg-success/10", quiet: "border-border bg-muted" } as const;

export function QuestionCard(props: { item: () => QuestionItem }) {
  const id = () => props.item().questionId;
  const question = () => props.item().question;
  const answered = () => props.item().answered;
  const who = () => (props.item().agent === "specialist" ? t("chat.specialist") : t("chat.orchestrator"));
  const tone = (): GlyphTone => (answered() === undefined ? "primary" : "neutral");

  /** The input's text: what the person typed, or the question's default until they do. */
  const value = () => {
    const typed = values()[id()];
    if (typed !== undefined) return typed;
    return question().kind === "yesno" ? "" : String(question().default);
  };
  const busy = () => sending()[id()] === true;
  const error = () => errors()[id()] ?? "";

  const setValue = (text: string) => values.set({ ...values(), [id()]: text });
  const setError = (text: string) => errors.set({ ...errors(), [id()]: text });
  const clearValue = () => {
    if (values()[id()] === undefined) return;
    const next = { ...values() };
    delete next[id()];
    values.set(next);
  };

  const answer = (value: Answer) => {
    if (busy()) return;
    setError("");
    sending.set({ ...sending(), [id()]: true });
    try {
      answerQuestion(props.item(), value);
      // The answer is on the card's compact line now; the input it came from is done.
      clearValue();
    } catch (failure) {
      setError((failure as Error).message);
    } finally {
      const next = { ...sending() };
      delete next[id()];
      sending.set(next);
    }
  };

  const submit = () => {
    if (question().kind === "number") {
      const number = Number(value());
      if (value().trim() === "" || !Number.isFinite(number)) {
        setError(t("chat.enterNumber"));
        return;
      }
      answer(number);
      return;
    }
    answer(value());
  };

  return (
    <>
      {answered() === undefined ? (
        <View
          class={`ml-10 overflow-hidden border border-primary/40 bg-card ${round("card")}`}
          accessibilityLabel={`question-card ${id()}`}
        >
          {/* Header: who asks and which agent it comes from (legacy `CardHeader`). */}
          <View class="gap-1.5 border-b border-border/60 px-3 py-2.5">
            <View class="flex-row items-center gap-2">
              <Glyph name="MessageCircleQuestion" size={GLYPH_SIZE.nav} tone="primary" />
              <Text class="min-w-0 text-sm font-medium text-foreground">{`${who()} ${t("chat.asks")}`}</Text>
            </View>
            {(props.item().agent ?? "") === "" ? null : <Badge text={props.item().agent} tone="info" />}
          </View>
          {/* Body: the question as it arrived, its reason, its kind of input and the deadline. */}
          <View class="gap-3 px-3 py-3">
            <View class="gap-1">
              {/* One `Text` per line: the engine has no whitespace class, so the line break is drawn;
                  the empty line carries a space to keep its height. */}
              <View accessibilityLabel={`question-prompt ${id()}`}>
                {question().prompt.split("\n").map((line) => (
                  <Text class="text-sm font-medium text-foreground">{line === "" ? " " : line}</Text>
                ))}
              </View>
              <Text class="text-xs text-muted-foreground">{question().reason}</Text>
            </View>
            {question().kind === "choice" ? (
              <View accessibilityLabel={`question ${id()} choices`} class="min-w-0">
                <RadioGroup axis="vertical" class="min-w-0 gap-1">
                  {(question().choices ?? []).map((choice) => (
                    <Radio
                      checked={value() === choice}
                      disabled={busy()}
                      onChange={() => setValue(choice)}
                      accessibilityLabel={`question ${id()} choice ${choice}`}
                      class={`group min-w-0 flex-row items-center gap-2 px-2 py-1.5 hover:bg-accent/60 checked:bg-primary/10 ${round("control")} ${FOCUS} ${DISABLED}`}
                    >
                      <View class="size-4 shrink-0 items-center justify-center rounded-full border border-border group-checked:border-primary">
                        <View class="size-2 rounded-full bg-primary opacity-0 group-checked:opacity-100" />
                      </View>
                      <Text class="min-w-0 flex-1 text-sm text-foreground">{choice}</Text>
                    </Radio>
                  ))}
                </RadioGroup>
              </View>
            ) : null}
            {question().kind === "number" ? (
              <NumberInput
                accessibilityLabel={`question ${id()} input`}
                value={value().trim() === "" ? null : (Number.isFinite(Number(value())) ? Number(value()) : null)}
                onChange={(event) => setValue(event.value === null ? "" : String(event.value))}
                class={`h-9 w-48 inline-flex flex-row items-center overflow-hidden border border-border/80 bg-input hover:border-ring/70 focus-within:border-ring focus-within:ring-2 focus-within:ring-ring/30 ${round("control")}`}
                inputClass="min-w-0 flex-1 bg-transparent px-3 text-sm text-foreground"
                decrementButtonClass={`h-full w-7 shrink-0 items-center justify-center text-muted-foreground hover:bg-accent ${DISABLED}`}
                incrementButtonClass={`h-full w-7 shrink-0 items-center justify-center text-muted-foreground hover:bg-accent ${DISABLED}`}
                decrementButton={<Glyph name="Minus" size={GLYPH_SIZE.badge} tone="neutral" />}
                incrementButton={<Glyph name="Plus" size={GLYPH_SIZE.badge} tone="neutral" />}
              />
            ) : null}
            {question().kind === "text" ? (
              <Input
                accessibilityLabel={`question ${id()} input`}
                multiline
                value={value()}
                onChange={(event) => setValue(event.value)}
                class={`min-h-20 border border-border/80 bg-input px-3 py-2 text-sm text-foreground hover:border-ring/70 focus:border-ring focus:ring-2 focus:ring-ring/30 ${round("control")}`}
              />
            ) : null}
            <Text class="text-xs text-muted-foreground">{`${t("chat.timeoutFallback")} ${show(question().default)}`}</Text>
            {error() === "" ? null : (
              <TonePanel tone="destructive" icon="TriangleAlert" label={`question-error ${id()}`}>
                <Text class="text-sm text-foreground">{error()}</Text>
              </TonePanel>
            )}
          </View>
          {/* Footer: the answer, aligned to the end (legacy `CardFooter`). */}
          <View class="flex-row flex-wrap justify-end gap-2 border-t border-border/60 px-3 py-2">
            {question().kind === "yesno" ? (
              <>
                <ActionButton
                  label={t("chat.no")}
                  accessibilityLabel={`question ${id()} no`}
                  small
                  disabled={busy()}
                  onPress={() => answer(false)}
                />
                <ActionButton
                  label={t("chat.yes")}
                  accessibilityLabel={`question ${id()} yes`}
                  small
                  primary
                  disabled={busy()}
                  onPress={() => answer(true)}
                />
              </>
            ) : (
              <ActionButton
                icon="Send"
                label={t("chat.answer")}
                accessibilityLabel={`question ${id()} answer`}
                small
                primary
                disabled={busy()}
                onPress={submit}
              />
            )}
          </View>
        </View>
      ) : (
        <View class="ml-10 min-w-0 max-w-full flex-col gap-1" accessibilityLabel={`question-card answered ${id()}`}>
          <View class="flex-row flex-wrap items-center gap-2">
            <Glyph name="MessageCircleQuestion" size={GLYPH_SIZE.section} tone={tone()} />
            <Text class="text-xs text-muted-foreground">{`${who()}:`}</Text>
            <View
              class={`min-w-0 max-w-full self-start border px-1.5 py-0.5 ${round("chip")} ${
                answered()?.origin === "user" || answered()?.origin === "orchestrator" ? ANSWER_TONE.settled : ANSWER_TONE.quiet
              }`}
              accessibilityLabel={`question-answer ${id()}`}
            >
              <Text class="min-w-0 max-w-full text-xs text-foreground">{show(answered()?.answer ?? "")}</Text>
            </View>
            {answered()?.origin === "orchestrator" ? (
              <Text class="text-xs text-muted-foreground">{t("chat.answeredByOrchestrator")}</Text>
            ) : null}
            {answered()?.origin === "user" || answered()?.origin === "orchestrator" ? null : (
              <Text class="text-xs text-muted-foreground">{`(${t("chat.default")}, ${answered()?.origin ?? ""})`}</Text>
            )}
          </View>
          <Text class="min-w-0 max-w-full text-xs text-foreground">{question().prompt}</Text>
        </View>
      )}
    </>
  );
}
