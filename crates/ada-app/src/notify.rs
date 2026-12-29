//! Desktop notifications, ported from the legacy `push` funnel (`src/main/core.ts` 172-209).
//!
//! A notification is shown only when every gate the legacy had lets it through, in this order:
//!
//! 1. the app window is not focused — the legacy skipped the notification while the user was
//!    already looking at the app (`BrowserWindow.getAllWindows().some((w) => w.isFocused())`,
//!    `core.ts:174`);
//! 2. `nativeNotifications` (Settings → General → Desktop notifications) is on;
//! 3. the local time is outside the quiet window (`quietHoursEnabled`, `quietHoursStart`,
//!    `quietHoursEnd`);
//! 4. the switch of the reason is on: `notifyOnCompletion` for a task that finished,
//!    `notifyOnError` for one that failed, `notifyOnQuestion` for a question or an approval.
//!
//! Which events notify, and with which text — all of it the legacy's:
//!
//! * A task ends `done` → `notify.taskDoneTitle` and the task request cut to 180 characters
//!   (`core.ts:203`, `p.task.request.slice(0, 180)`).
//! * A task ends `failed` → `notify.taskFailedTitle` and the same body. A turn the user cancelled
//!   ends `failed` with `Cancelled` in this port where the legacy stored `cancelled`
//!   (`runner.ts:1152`) and never notified it, so [`task_end`] is not called for a cancellation.
//! * A question waits for the user → `notify.questionTitle` and the prompt cut to 200 characters
//!   (`runner.ts:2222`, `question.prompt.slice(0, 200)`).
//! * An approval waits for the user → the same title and the legacy approval summary
//!   `Waiting for your decision on …` (`runner.ts:1249`).
//!
//! The titles are the legacy locale strings (`src/shared/locales/*.ts`, `notify.*`), verbatim and
//! for every language the project ships, like [`crate::tray`] does with the tray menu. The
//! language is the saved interface language resolved the way the rest of the shell resolves it
//! ([`crate::nsh::start_locale`]: `system` follows `ADA_LOCALE`, an unknown value takes English,
//! which is also the legacy `translate` fallback).
//!
//! ## The quiet window
//!
//! Exactly the legacy `quiet` (`core.ts:177-195`) over `quietHoursStart`/`quietHoursEnd` as
//! `HH:MM`, read on the local clock:
//!
//! * `start < end` is a window inside one day and the current minute counts when
//!   `start <= now < end`;
//! * `start > end` crosses midnight and the current minute counts when `now >= start` **or**
//!   `now < end` — 22:00–08:00 silences 22:00 through 07:59 and stops at 08:00;
//! * `start == end` is not a window, and an unreadable time is not either: the legacy answered
//!   `false` for both, so notifications stay on.
//!
//! ## Threads and failures
//!
//! Settings are read only when one of those events arrives — the legacy comment: these are rare
//! while events in general are not (`core.ts:198`) — from the stored document over the defaults.
//! A read that fails leaves the defaults, whose `nativeNotifications` is off.
//!
//! [`show`] hands the notification to `notify-rust` on its own thread: the D-Bus call blocks, and
//! neither the shell loop nor a turn's worker may wait on it. A notification that cannot be shown
//! is written to the log and never fails the turn.
use ada_domain::TaskState;
use futures_channel::mpsc::UnboundedSender;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use chrono::Timelike;

use crate::nsh::Event;
use crate::settings;

/// The application name the desktop shows with the notification: the legacy `productName`
/// (`package.json`), which is what Electron's `Notification` carried.
#[cfg_attr(target_os = "macos", allow(dead_code))]
const APP_NAME: &str = "ADA";

/// The task request is cut like the legacy `p.task.request.slice(0, 180)`.
const REQUEST_CHARS: usize = 180;

/// A question's notification carries the prompt cut like `question.prompt.slice(0, 200)`.
const QUESTION_CHARS: usize = 200;

/// The host event the views listen for to show a native notification (`notifications.ts`).
pub const EVENT: &str = "ada.notify";

/// The host channel sink, registered once when the host starts (`nsh::start_on_channel`).
static SINK: OnceLock<Mutex<Option<UnboundedSender<Event>>>> = OnceLock::new();

fn sink() -> &'static Mutex<Option<UnboundedSender<Event>>> {
    SINK.get_or_init(|| Mutex::new(None))
}

/// Registers the channel notifications are forwarded to (the views' host connection).
pub fn set_sink(tx: UnboundedSender<Event>) {
    if let Ok(mut guard) = sink().lock() {
        *guard = Some(tx);
    }
}

/// The `{title, body}` payload of `ada.notify`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn payload(title: &str, body: &str) -> Value {
    serde_json::json!({ "title": title, "body": body })
}

/// Forwards one notification to the views through the registered channel.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn send_to_views(title: &str, body: &str) -> Result<(), &'static str> {
    let guard = sink().lock().map_err(|_| "host sink lock poisoned")?;
    let Some(tx) = guard.as_ref() else {
        return Err("no host channel registered");
    };
    tx.unbounded_send(Event::Chat {
        name: EVENT,
        data: payload(title, body),
    })
    .map_err(|_| "host channel closed")
}

/// Why a notification is a candidate. The title key and the switch both follow from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// A task finished: `notify.taskDoneTitle`, `notifyOnCompletion`.
    Completed,
    /// A task failed: `notify.taskFailedTitle`, `notifyOnError`.
    Failed,
    /// A question or an approval waits: `notify.questionTitle`, `notifyOnQuestion`.
    Question,
}

/// The three legacy notification titles of one language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Titles {
    pub done: &'static str,
    pub failed: &'static str,
    pub question: &'static str,
}

/// Every language the project ships, with the legacy `notify.*` strings verbatim
/// (`src/shared/locales/<code>.ts`). `system` never reaches here: [`crate::nsh::start_locale`]
/// resolves it to a language code first.
pub const TITLES: [(&str, Titles); 14] = [
    (
        "en",
        Titles {
            done: "Task finished",
            failed: "Task failed",
            question: "Waiting for you",
        },
    ),
    (
        "es",
        Titles {
            done: "Tarea terminada",
            failed: "Tarea fallida",
            question: "Te espera",
        },
    ),
    (
        "ca",
        Titles {
            done: "Tasca acabada",
            failed: "La tasca ha fallat",
            question: "T'espera",
        },
    ),
    (
        "fr",
        Titles {
            done: "Tâche terminée",
            failed: "Tâche échouée",
            question: "Vous attend",
        },
    ),
    (
        "pt",
        Titles {
            done: "Tarefa concluída",
            failed: "Tarefa falhou",
            question: "Esperando você",
        },
    ),
    (
        "de",
        Titles {
            done: "Aufgabe beendet",
            failed: "Aufgabe fehlgeschlagen",
            question: "Wartet auf Sie",
        },
    ),
    (
        "it",
        Titles {
            done: "Attività conclusa",
            failed: "Attività fallita",
            question: "Ti aspetta",
        },
    ),
    (
        "zh",
        Titles {
            done: "任务完成",
            failed: "任务失败",
            question: "等待你",
        },
    ),
    (
        "ja",
        Titles {
            done: "タスク完了",
            failed: "タスク失敗",
            question: "あなたの回答待ち",
        },
    ),
    (
        "ko",
        Titles {
            done: "작업 완료",
            failed: "작업 실패",
            question: "응답 대기 중",
        },
    ),
    (
        "ar",
        Titles {
            done: "انتهت المهمة",
            failed: "فشلت المهمة",
            question: "بانتظارك",
        },
    ),
    (
        "uk",
        Titles {
            done: "Завдання завершено",
            failed: "Завдання не вдалося",
            question: "Чекає на вас",
        },
    ),
    (
        "ru",
        Titles {
            done: "Задача завершена",
            failed: "Задача завершилась сбоем",
            question: "Ждёт вашего ответа",
        },
    ),
    (
        "hi",
        Titles {
            done: "कार्य पूरा हुआ",
            failed: "कार्य विफल",
            question: "आपका इंतज़ार",
        },
    ),
];

/// The titles for an interface language; anything unknown takes English, as the legacy
/// `translate` falls back to `MESSAGES.en`.
pub fn titles(language: &str) -> &'static Titles {
    TITLES
        .iter()
        .find(|(code, _)| *code == language)
        .map(|(_, titles)| titles)
        .unwrap_or(&TITLES[0].1)
}

impl Reason {
    /// The legacy `notify.*` title of this reason in an interface language.
    pub fn title(self, language: &str) -> &'static str {
        let titles = titles(language);
        match self {
            Self::Completed => titles.done,
            Self::Failed => titles.failed,
            Self::Question => titles.question,
        }
    }

    /// The switch this reason answers to, and its legacy `DEFAULT_SETTINGS` value.
    fn switch(self) -> (&'static str, bool) {
        match self {
            Self::Completed => ("notifyOnCompletion", true),
            Self::Failed => ("notifyOnError", true),
            Self::Question => ("notifyOnQuestion", true),
        }
    }
}

/// A boolean setting, with the legacy default when the document holds anything else.
fn flag(settings: &Value, key: &str, default: bool) -> bool {
    settings
        .get(key)
        .and_then(Value::as_bool)
        .unwrap_or(default)
}

/// `HH:MM` as the minute of the day, parsed the way the legacy did (`Number` on each half of the
/// split): both halves must read as a number, and only the first two are read. `None` is the
/// legacy `NaN`.
fn minute_of_clock(text: &str) -> Option<i64> {
    let mut parts = text.split(':').map(|part| part.trim().parse::<i64>());
    match (parts.next(), parts.next()) {
        (Some(Ok(hour)), Some(Ok(minute))) => Some(hour * 60 + minute),
        _ => None,
    }
}

/// Whether the quiet window is on at `minute` (minutes since local midnight), exactly the legacy
/// `quiet`: the window wraps midnight when the start is later than the end, and neither an empty
/// window (`start == end`) nor an unreadable time silences anything.
pub fn quiet(settings: &Value, minute: i64) -> bool {
    if !flag(settings, "quietHoursEnabled", false) {
        return false;
    }
    let Some(start) = settings
        .get("quietHoursStart")
        .and_then(Value::as_str)
        .and_then(minute_of_clock)
    else {
        return false;
    };
    let Some(end) = settings
        .get("quietHoursEnd")
        .and_then(Value::as_str)
        .and_then(minute_of_clock)
    else {
        return false;
    };
    if start == end {
        return false;
    }
    if start < end {
        minute >= start && minute < end
    } else {
        minute >= start || minute < end
    }
}

/// The minute of the local day, the legacy `now.getHours() * 60 + now.getMinutes()`.
fn local_minute() -> i64 {
    let now = chrono::Local::now().time();
    i64::from(now.hour() * 60 + now.minute())
}

/// Whether the app window is focused, kept by the shell (`observe_window_activation`) so the
/// turn's worker reads it without reaching into the UI thread. The legacy read it at the moment
/// of the event; there is one window, so one flag is the whole answer.
static WINDOW_FOCUSED: AtomicBool = AtomicBool::new(false);

pub fn set_window_focused(focused: bool) {
    WINDOW_FOCUSED.store(focused, Ordering::Relaxed);
}

pub fn window_focused() -> bool {
    WINDOW_FOCUSED.load(Ordering::Relaxed)
}

/// What a candidate event would show, or `None` when a gate refuses it. The whole policy of the
/// legacy `push` funnel, with the clock and the focus handed in so it can be reasoned about.
pub fn announce(
    settings: &Value,
    reason: Reason,
    body: &str,
    minute: i64,
    focused: bool,
) -> Option<(&'static str, String)> {
    if focused || !flag(settings, "nativeNotifications", false) {
        return None;
    }
    if quiet(settings, minute) {
        return None;
    }
    let (switch, default) = reason.switch();
    if !flag(settings, switch, default) {
        return None;
    }
    let language = settings
        .get("language")
        .and_then(Value::as_str)
        .unwrap_or("system");
    Some((reason.title(&crate::nsh::start_locale(language)), body.to_owned()))
}

/// A text cut to `limit` characters. The legacy cut UTF-16 code units; a character boundary is
/// the closest a Rust string allows and never splits a glyph.
fn shorten(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// Shows a notification on its own thread. The D-Bus call blocks and can fail (no notification
/// daemon, no session bus); neither reaches the caller, and a failure is only written to the log.
///
/// On macOS the notification goes through the host event `ada.notify` so the NSH views call
/// `Notifications.show` and macOS displays the ADA icon instead of the generic AppleScript one.
/// If the host channel is absent or closed, the failure is logged honestly and nothing else is
/// attempted.
pub fn show(title: &str, body: &str) {
    #[cfg(target_os = "macos")]
    {
        if let Err(reason) = send_to_views(title, body) {
            eprintln!("ADA: notification: host event not delivered ({reason}); notification not shown");
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let title = title.to_owned();
        let body = body.to_owned();
        let spawned = std::thread::Builder::new()
            .name("ada-notify".into())
            .spawn(move || {
                if let Err(error) =
                    crate::platform::desktop::send_notification(&title, &body, APP_NAME)
                {
                    eprintln!("ADA: notification: {error}");
                }
            });
        if let Err(error) = spawned {
            eprintln!("ADA: notification: could not start its thread: {error}");
        }
    }
}

/// The settings a candidate event reads: the stored document over the defaults, as the legacy
/// `getSettings()` returned. A read that fails keeps the defaults, where notifications are off.
fn settings_of(store: &ada_store::Store) -> Value {
    crate::usage::stored_settings(store).unwrap_or_else(|error| {
        eprintln!("ADA: notification: cannot read the settings: {error}");
        settings::defaults()
    })
}

/// Announces a task that ended `done` or `failed`, with the task request as the body.
/// Any other state is not a notification (the legacy only looked at `done` and `failed`).
pub fn task_end(store: &ada_store::Store, state: TaskState, request: &str) {
    let reason = match state {
        TaskState::Done => Reason::Completed,
        TaskState::Failed => Reason::Failed,
        _ => return,
    };
    candidate(store, reason, shorten(request, REQUEST_CHARS));
}

/// Announces a question that waits for the user: the legacy `question.asked` summary.
pub fn question(store: &ada_store::Store, prompt: &str) {
    candidate(store, Reason::Question, shorten(prompt, QUESTION_CHARS));
}

/// Announces an approval that waits for the user, with the legacy `approval.requested` summary
/// (`runner.ts:1249`) for the one tool it names.
pub fn approval(store: &ada_store::Store, tool: &str) {
    candidate(
        store,
        Reason::Question,
        format!("Waiting for your decision on {tool}"),
    );
}

fn candidate(store: &ada_store::Store, reason: Reason, body: String) {
    let settings = settings_of(store);
    if let Some((title, body)) = announce(&settings, reason, &body, local_minute(), window_focused())
    {
        show(title, &body);
    }
}

