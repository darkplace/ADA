//! OpenUI replies: the block the orchestrator reads when `settings.interactiveReplies` is on.
//!
//! Ported from the legacy `src/main/openui.ts` (preamble and the additional rules) and
//! `src/shared/openui.spec.json` (the 18 components), which the legacy handed to
//! `@openuidev/lang-core`'s `generateSystemPrompt`. This build carries no copy of that package, so
//! the document travels as it is ([`SPEC`], byte for byte) instead of being re-rendered into prose:
//! the closed list the model may write and the list the views draw stay the same file, and any
//! future edit to the library reaches the prompt without a second transcription.
//!
//! The legacy gates the block on `project.openui`, which `runner.ts` fills from
//! `settings.interactiveReplies`; the default is `false` (`settings.rs`, the legacy
//! `DEFAULT_SETTINGS`), so an install that never turns it on never sees a program.
//!
//! The two view tools (`task_snapshot` and `project_tasks`) are part of the block because the shell
//! answers them ([`crate::view_tools`], from the snapshot it already holds): a `Query` the views
//! cannot answer would draw nothing, which is why the prompt names only what is implemented.
use serde_json::Value;

/// The settings field that turns the block on.
pub const SETTING: &str = "interactiveReplies";

/// The legacy `src/shared/openui.spec.json`: `root`, the 18 components with their signatures and
/// descriptions, the groups and the JSON schema, exactly as the views' library is generated from.
pub const SPEC: &str = include_str!("openui.spec.json");

/// The legacy `PREAMBLE`, sentence for sentence.
pub const PREAMBLE: [&str; 6] = [
    "You are the orchestrator of a reverse-engineering and software-engineering task in ADA.",
    "Use OpenUI Lang for a final answer when structure helps: an inventory, a comparison, a status summary, a plan, a table of findings or a small dashboard.",
    "Use Markdown for a short conversational answer, a question, a warning or an explanation that does not benefit from a component.",
    "Never mix a Markdown answer and an OpenUI program in the same final message. Never wrap the program in a code fence.",
    "All tool calls, delegations and approvals keep their existing behaviour; OpenUI only changes how you present the final answer.",
    "The OpenUI program must start with root = Stack([...]). Use only the components listed here.",
];

/// The legacy `additionalRules`, plus the grammar constraints that keep programs renderable.
pub const RULES: [&str; 7] = [
    "Use OpenUI for the final answer only, not for intermediate planning or tool calls.",
    "When the task is still running, answer with Markdown; when it is finished, prefer OpenUI if the result has structure.",
    "Keep programs small: one root, a few cards and the data the user needs.",
    "Never invent a component or a prop; the component list is closed.",
    "In Stack and Card children arrays, write only component calls; prose goes inside Text(\"...\"), never as a bare string or number child.",
    "Keep every opening parenthesis and bracket matched by one closing delimiter; never add an extra `]` or `)` at the end of the program.",
    "Never wrap the program in a code fence.",
];

/// How a program is written: the shape the legacy test and its tool examples use (`name = Call(args)`,
/// a statement referenced by its name, `root` as the entry point).
const SYNTAX: &str = "An OpenUI Lang program is one statement per line, `name = Component(args)`, \
where an argument may be a literal, a list, an object or the name of another statement; the program \
starts at `root` and every other statement must be reachable from it.";

/// The `Query` statement: the legacy `@openuidev/lang-core` documented it through its `tools`
/// option, so the generated prompt carried the same three arguments.
const QUERY: &str = "A read-only tool call is `name = Query(tool, args, defaults)`: `tool` is one of \
the view tools below, `args` is always `{}`, and `defaults` has the shape of the tool's output and \
is drawn while the call runs. The statement's name holds the output: `status.state`.";

/// The legacy `TOOLS` of `src/main/openui.ts`, answered by the shell (see [`crate::view_tools`]).
/// The output shapes are the legacy `outputSchema`s.
pub const TOOLS: [(&str, &str, &str); 2] = [
    (
        "task_snapshot",
        "The current task's state, project and cost, for a status dashboard.",
        "{state: string, project: string, model: string, costUsd: number, tasks: number}",
    ),
    (
        "project_tasks",
        "The project's tasks with their state, creation time and cost, for a live table.",
        "{rows: [{request: string, state: string, createdAt: string, costUsd: number}]}",
    ),
];

/// The legacy `toolExamples`, line for line.
pub const TOOL_EXAMPLES: [&str; 2] = [
    "status = Query(\"task_snapshot\", {}, {state: \"\", project: \"\", model: \"\", costUsd: 0, tasks: 0})",
    "root = Stack([Card(\"Task status\", [KeyValue([{label: \"State\", value: status.state}, {label: \"Project\", value: status.project}])])])",
];

/// Whether the person turned the block on. A missing field is the default: off.
pub fn enabled(settings: &Value) -> bool {
    settings
        .get(SETTING)
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// The instructions alone: preamble, rules, syntax and the component library.
pub fn instructions() -> String {
    let mut text = String::from("Interactive replies (OpenUI Lang):\n");
    text.push_str(&PREAMBLE.join(" "));
    text.push_str("\n\nRules:\n");
    for rule in RULES {
        text.push_str("- ");
        text.push_str(rule);
        text.push('\n');
    }
    text.push('\n');
    text.push_str(SYNTAX);
    text.push_str("\n\n");
    text.push_str(QUERY);
    text.push_str(
        "\n\nView tools (read-only, answered by ADA from what the window already shows):\n",
    );
    for (name, description, output) in TOOLS {
        text.push_str("- ");
        text.push_str(name);
        text.push_str(": ");
        text.push_str(description);
        text.push_str(" The output is ");
        text.push_str(output);
        text.push('\n');
    }
    text.push_str("Example:\n");
    for line in TOOL_EXAMPLES {
        text.push_str(line);
        text.push('\n');
    }
    text.push_str("\nThe component library, the closed list this app can draw (JSON):\n");
    text.push_str(SPEC);
    text
}

/// The orchestrator's system prompt: `base` and, when `interactiveReplies` is on, the block after it.
pub fn system_prompt(settings: &Value, base: String) -> String {
    if !enabled(settings) {
        return base;
    }
    format!("{base}\n\n{}", instructions())
}
