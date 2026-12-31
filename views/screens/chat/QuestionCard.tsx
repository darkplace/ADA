import { Text, View, signal } from "nsh";
import { Input, NumberInput, Pagination, Radio, RadioGroup, type PaginationItemState } from "nsh/base";
import { answerQuestion, clearQuestionError, questionErrors, type QuestionItem } from "../../chat";
import { GLYPH_SIZE, Glyph } from "../../glyph";
import { t } from "../../store";
import type { Answer } from "../../types";
import { ActionButton, DISABLED, FOCUS, round, Tip } from "../../ui/kit";
import { Badge, TonePanel } from "../../ui/surfaces";

/*
  A question an agent asked, with the input its kind calls for (legacy `QuestionCard.tsx:19-104`).
  The card is composed as the legacy's `Card` has it — header, body and footer, each with its rule —
  because `nsh/base` carries no card; `Badge` and `TonePanel` are the kit's (`ui/surfaces.tsx`), and
  the prompt keeps its line breaks one `Text` per line, since the engine has no whitespace class.
  Only pending questions reach this card; `QuestionsPager` shows one at a time with a native pager.
*/

/** The text of each question's input, by question id. Its default fills it when the kind has one. */
const values = signal<Record<string, string>>({});
/** The free-text answer of each choice question, by question id: exclusive with the selected option. */
const freeTexts = signal<Record<string, string>>({});
/** What went wrong with each question's answer, by question id. */
const errors = signal<Record<string, string>>({});
/** The questions whose answer is on its way, by question id. */
const sending = signal<Record<string, boolean>>({});

/** An answer as the person reads it: the word of a yes/no, the number or the text as it is. */
const show = (answer: Answer): string =>
  typeof answer === "boolean" ? (answer ? t("chat.yes") : t("chat.no")) : String(answer);

/** Where the pager is among the pending questions, and how the person moves to another one. */
export interface QuestionPagerState {
  /** Zero-based index of the question shown. */
  index: number;
  /** Pending questions in the panel. */
  total: number;
  /** Moves to the zero-based index chosen in the pager. */
  onSelect: (index: number) => void;
}

/** The numeric position and previous/next pager of the pending questions, in the card header. */
function QuestionPager(props: { page: () => QuestionPagerState | null }) {
  const page = () => props.page();
  /** The position in words for assistive technologies; the visible indicator stays numeric. */
  const progress = (): string => {
    const pager = page();
    if (pager === null) return "";
    return t("chat.questionProgress").replace("{current}", String(pager.index + 1)).replace("{total}", String(pager.total));
  };
  return (
    <>
      {page() === null ? null : (
        <Pagination
          compact
          page={page()!.index + 1}
          totalPages={page()!.total}
          accessibilityLabel={t("chat.questionsPager")}
          previousAccessibilityLabel={t("chat.previousQuestion")}
          nextAccessibilityLabel={t("chat.nextQuestion")}
          onChange={(event) => page()?.onSelect(event.page - 1)}
          class="flex-row items-center gap-1"
          itemClass={`size-7 flex-row items-center justify-center border border-border/70 bg-card text-foreground hover:bg-accent active:bg-accent/80 ${round("control")} ${FOCUS} ${DISABLED}`}
          renderItem={(item: PaginationItemState) =>
            item.kind === "previous" ? (
              <Tip text={t("chat.previousQuestion")}>
                <Glyph name="ChevronLeft" size={GLYPH_SIZE.action} tone="neutral" />
              </Tip>
            ) : item.kind === "next" ? (
              <Tip text={t("chat.nextQuestion")}>
                <Glyph name="ChevronRight" size={GLYPH_SIZE.action} tone="neutral" />
              </Tip>
            ) : item.kind === "ellipsis" ? (
              <Text class="text-xs text-muted-foreground">…</Text>
            ) : (
              <Text class="font-mono text-xs tabular-nums text-foreground">{String(item.page)}</Text>
            )
          }
        >
          <Text accessibilityLabel={progress()} class="min-w-9 text-center text-xs font-medium tabular-nums text-muted-foreground">
            {`${page()!.index + 1}/${page()!.total}`}
          </Text>
        </Pagination>
      )}
    </>
  );
}

export function QuestionCard(props: { item: () => QuestionItem; pager?: () => QuestionPagerState | null }) {
  const id = () => props.item().questionId;
  const question = () => props.item().question;
  const who = () => (props.item().agent === "specialist" ? t("chat.specialist") : t("chat.orchestrator"));
  const page = (): QuestionPagerState | null => (props.pager === undefined ? null : props.pager());

  /** The input's text: what the person typed, or the question's default until they do. */
  const value = () => {
    const typed = values()[id()];
    if (typed !== undefined) return typed;
    return question().kind === "yesno" ? "" : String(question().default);
  };
  const busy = () => sending()[id()] === true;
  const error = () => errors()[id()] || questionErrors()[id()] || "";
  /** The selected option of a choice question: its default until the person picks or types. */
  const picked = () => (values()[id()] === undefined ? String(question().default) : (values()[id()] ?? ""));
  /** The typed free answer of a choice question; empty while an option is selected. */
  const freeText = () => freeTexts()[id()] ?? "";

  const setValue = (text: string) => values.set({ ...values(), [id()]: text });
  const setError = (text: string) => errors.set({ ...errors(), [id()]: text });
  const clearFreeText = () => {
    if (freeTexts()[id()] === undefined) return;
    const next = { ...freeTexts() };
    delete next[id()];
    freeTexts.set(next);
  };
  /** Typing a free answer clears the selected option; selecting an option clears the typed answer. */
  const setFreeText = (text: string) => {
    freeTexts.set({ ...freeTexts(), [id()]: text });
    if (picked() !== "") setValue("");
  };
  const choose = (choice: string) => {
    setValue(choice);
    clearFreeText();
  };

  const answer = (value: Answer) => {
    const item = props.item();
    const questionId = item.questionId;
    if (sending()[questionId] === true) return;
    clearQuestionError(questionId);
    errors.set({ ...errors(), [questionId]: "" });
    sending.set({ ...sending(), [questionId]: true });
    try {
      answerQuestion(item, value);
      // The pending filter drops the answered question from the panel now; its input is done.
      const nextValues = { ...values() };
      delete nextValues[questionId];
      values.set(nextValues);
      const nextFree = { ...freeTexts() };
      delete nextFree[questionId];
      freeTexts.set(nextFree);
    } catch (failure) {
      errors.set({ ...errors(), [questionId]: (failure as Error).message });
    } finally {
      const next = { ...sending() };
      delete next[questionId];
      sending.set(next);
    }
  };

  const submit = () => {
    if (question().kind === "choice") {
      const text = freeText().trim();
      if (text !== "") {
        answer(text);
        return;
      }
      const choice = picked();
      if (choice !== "") {
        answer(choice);
        return;
      }
      setError(t("chat.requiredAnswer"));
      return;
    }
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
    <View
      class={`ml-10 overflow-hidden border border-primary/40 bg-card ${round("card")}`}
      accessibilityLabel={`question-card ${id()}`}
    >
      {/* Header: who asks, which agent it comes from (legacy `CardHeader`) and the pending pager. */}
      <View class="flex-row flex-wrap items-center gap-2 border-b border-border/60 px-3 py-2.5">
        <View class="min-w-0 flex-1 gap-1.5">
          <View class="flex-row items-center gap-2">
            <Glyph name="MessageCircleQuestion" size={GLYPH_SIZE.nav} tone="primary" />
            <Text class="min-w-0 text-sm font-medium text-foreground">{`${who()} ${t("chat.asks")}`}</Text>
          </View>
          {(props.item().agent ?? "") === "" ? null : <Badge text={props.item().agent} tone="info" />}
        </View>
        <QuestionPager page={page} />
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
          <>
            <View accessibilityLabel={`question ${id()} choices`} class="min-w-0">
              <RadioGroup axis="vertical" class="min-w-0 gap-1">
                {(question().choices ?? []).map((choice) => (
                  <Radio
                    checked={picked() === choice}
                    disabled={busy()}
                    onChange={() => choose(choice)}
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
            <View class="min-w-0 gap-1">
              <Text class="text-xs text-muted-foreground">{t("chat.freeTextLabel")}</Text>
              <Input
                accessibilityLabel={`question ${id()} free text`}
                placeholder={t("chat.freeTextPlaceholder")}
                value={freeText()}
                maxLength={4000}
                disabled={busy()}
                onChange={(event) => setFreeText(event.value)}
                class={`h-9 min-w-0 border border-border/80 bg-input px-3 text-sm text-foreground hover:border-ring/70 ${round("control")} ${FOCUS} ${DISABLED}`}
              />
            </View>
          </>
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
  );
}

/**
 * The pending questions of a task as one paged card: only the current question is drawn, the
 * native pager moves between them and each question's unfinished input stays keyed by its id.
 */
export function QuestionsPager(props: { items: () => QuestionItem[] }) {
  const index = signal(0);
  const rows = () => props.items();
  const total = () => rows().length;
  const position = () => Math.max(0, Math.min(index(), Math.max(0, total() - 1)));
  const current = () => rows()[position()] ?? null;
  const page = (): QuestionPagerState => ({
    index: position(),
    total: total(),
    onSelect: (next: number) => index.set(Math.max(0, Math.min(Math.max(0, total() - 1), next))),
  });
  const card = () => {
    const item = current();
    if (item === null) return null;
    return <QuestionCard item={() => current() ?? item} pager={page} />;
  };
  return <>{card()}</>;
}
