#![cfg(target_os = "linux")]
//! Linux host: GTK4 through the NSH Linux backend, unchanged from the Linux-only shell.

use std::cell::RefCell;
use std::rc::Rc;

use futures_util::StreamExt;

use crate::platform::host::nsh::gtk4::{self, gdk, gio, glib, prelude::*};

use crate::nsh;
use crate::ui::{self, Shell};

/// The GTK4 application window and the widgets the shell draws into.
///
/// Everything here is Linux-only; the shared shell in `ui.rs` sees only the `Window` methods.
#[derive(Clone)]
pub struct Window {
    app: gtk4::Application,
    inner: gtk4::ApplicationWindow,
    view_slot: gtk4::Box,
    fatal_box: gtk4::Box,
    fatal_reason: gtk4::Label,
}

impl Window {
    /// Wraps a freshly created `ApplicationWindow` and builds the view/fatal slots.
    pub(crate) fn new(app: gtk4::Application, window: gtk4::ApplicationWindow) -> Self {
        let root_box = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let view_slot = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        view_slot.set_vexpand(true);
        view_slot.set_hexpand(true);
        let fatal_box = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        fatal_box.set_vexpand(true);
        fatal_box.set_hexpand(true);
        fatal_box.set_valign(gtk4::Align::Center);
        fatal_box.set_halign(gtk4::Align::Center);
        let fatal_title = gtk4::Label::new(Some(ui::FATAL_LINE));
        let fatal_reason = gtk4::Label::new(None);
        fatal_box.append(&fatal_title);
        fatal_box.append(&fatal_reason);
        root_box.append(&view_slot);
        root_box.append(&fatal_box);
        window.set_child(Some(&root_box));
        Self {
            app,
            inner: window,
            view_slot,
            fatal_box,
            fatal_reason,
        }
    }

    /// Mounts the NSH AppView widget, or shows the fatal screen when it failed to start.
    pub(crate) fn mount(&self, host: Option<&nsh::NshHost>, failure: Option<&str>) {
        if let Some(host) = host {
            let widget = host.view.widget();
            widget.set_vexpand(true);
            widget.set_hexpand(true);
            self.view_slot.append(&widget);
            self.fatal_box.set_visible(false);
        } else {
            self.view_slot.set_visible(false);
            if let Some(reason) = failure {
                self.fatal_reason.set_text(reason);
            }
            self.fatal_box.set_visible(true);
        }
    }

    /// Removes every mounted view widget and hides the view slot.
    pub(crate) fn clear_views(&self) {
        while let Some(child) = self.view_slot.first_child() {
            self.view_slot.remove(&child);
        }
        self.view_slot.set_visible(false);
    }

    /// Shows the fatal reason in the window.
    pub(crate) fn show_failure(&self, reason: &str) {
        self.fatal_reason.set_text(reason);
        self.fatal_box.set_visible(true);
    }

    pub(crate) fn width(&self) -> i32 {
        self.inner.width()
    }

    pub(crate) fn is_active(&self) -> bool {
        self.inner.is_active()
    }

    pub(crate) fn is_decorated(&self) -> bool {
        self.inner.is_decorated()
    }

    pub(crate) fn undecorate(&self) -> Result<(), String> {
        self.inner.set_decorated(false);
        Ok(())
    }

    pub(crate) fn has_frame(&self) -> Option<bool> {
        Some(self.inner.is_decorated())
    }

    pub(crate) fn frame_extents(&self) -> Option<[u32; 4]> {
        None
    }

    pub(crate) fn hide(&self) -> Result<(), String> {
        self.inner.set_visible(false);
        Ok(())
    }

    pub(crate) fn show(&self) -> Result<(), String> {
        self.inner.set_visible(true);
        self.inner.present();
        Ok(())
    }

    pub(crate) fn present(&self) {
        self.inner.present();
    }

    /// Focus without changing visibility, as macOS/Windows views do through `focus()`.
    pub(crate) fn focus(&self) -> Result<(), String> {
        self.inner.present();
        Ok(())
    }

    /// The Linux GTK path still applies every lifecycle action directly (no host event needed).
    pub(crate) fn apply(&self, action: crate::window::Action) -> Result<(), String> {
        match action {
            crate::window::Action::Hide => self.hide(),
            crate::window::Action::Show => self.show(),
            crate::window::Action::Focus => self.focus(),
        }
    }

    pub(crate) fn quit(&self) {
        self.app.quit();
    }

    pub(crate) fn run_command(&self, command: crate::window::Command) -> Result<(), String> {
        match command {
            crate::window::Command::Minimize => self.inner.minimize(),
            crate::window::Command::ToggleMaximize => {
                if !self.inner.is_fullscreen() {
                    if self.inner.is_maximized() {
                        self.inner.unmaximize();
                    } else {
                        self.inner.maximize();
                    }
                }
            }
            crate::window::Command::Close => self.inner.close(),
            crate::window::Command::Drag => {
                if let Some(toplevel) = self.inner.surface().and_downcast::<gdk::Toplevel>()
                    && let Some(pointer) = gtk4::prelude::WidgetExt::display(&self.inner)
                        .default_seat()
                        .and_then(|seat| seat.pointer())
                {
                    let (_, sx, sy) = pointer.surface_at_position();
                    toplevel.begin_move(
                        &pointer,
                        gdk::BUTTON_PRIMARY as i32,
                        sx,
                        sy,
                        gdk::CURRENT_TIME,
                    );
                }
            }
        }
        Ok(())
    }
}

/// Wires the GTK4 window to the shell: close guard, resize/layout, shortcuts, focus and the
/// GLib main-context pumps for tray, instance and NSH events.
pub(crate) fn attach(shell: &Rc<RefCell<Shell>>) {
    let window = shell.borrow().platform_window().clone();
    let win = &window.inner;

    // The legacy `notify` skipped a notification while the app window had the focus.
    let focus_seen = win.clone();
    win.connect_is_active_notify(move |_| {
        crate::notify::set_window_focused(focus_seen.is_active());
    });

    // Close guard (`closeToTray` vs quit).
    let close_shell = Rc::downgrade(shell);
    win.connect_close_request(move |_| {
        if let Some(shell) = close_shell.upgrade() {
            shell.borrow_mut().close();
        }
        glib::Propagation::Stop
    });

    // Window resize updates `ada.layout`.
    let layout_shell = Rc::downgrade(shell);
    win.connect_realize(move |win| {
        if let Some(surface) = win.surface() {
            let layout_shell = layout_shell.clone();
            surface.connect_layout(move |_, width, _| {
                let layout_shell = layout_shell.clone();
                let width = width as f32;
                glib::idle_add_local_once(move || {
                    if let Some(shell) = layout_shell.upgrade()
                        && let Ok(this) = shell.try_borrow()
                    {
                        this.send_layout_for_width(width);
                    }
                });
            });
        }
    });

    // Global shortcuts (Bubble phase, so focused NSH inputs/terminal consume keys first).
    let key_shell = Rc::downgrade(shell);
    let keys = gtk4::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, state| {
        let mods = state
            & (gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::ALT_MASK
                | gdk::ModifierType::SHIFT_MASK);
        let ctrl = mods == gdk::ModifierType::CONTROL_MASK;
        let ctrl_shift =
            mods == (gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK);
        let ctrl_alt =
            mods == (gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK);
        let screen_idx = match key {
            gdk::Key::_1 if ctrl => Some(0usize),
            gdk::Key::_2 if ctrl => Some(1),
            gdk::Key::_3 if ctrl => Some(2),
            gdk::Key::_4 if ctrl => Some(3),
            _ => None,
        };
        if let Some(idx) = screen_idx {
            if let Some(shell) = key_shell.upgrade() {
                glib::idle_add_local_once(move || {
                    shell.borrow_mut().navigate(ui::SCREEN_IDS[idx]);
                });
            }
            return glib::Propagation::Stop;
        }
        if ctrl && matches!(key, gdk::Key::f | gdk::Key::F) {
            if let Some(shell) = key_shell.upgrade() {
                glib::idle_add_local_once(move || {
                    shell.borrow_mut().focus_search();
                });
            }
            return glib::Propagation::Stop;
        }
        if ctrl && matches!(key, gdk::Key::r | gdk::Key::R) {
            if let Some(shell) = key_shell.upgrade() {
                glib::idle_add_local_once(move || {
                    shell.borrow_mut().refresh();
                });
            }
            return glib::Propagation::Stop;
        }
        if (ctrl_shift || ctrl_alt) && matches!(key, gdk::Key::b | gdk::Key::B) {
            if let Some(shell) = key_shell.upgrade() {
                glib::idle_add_local_once(move || {
                    shell.borrow_mut().toggle_dock();
                });
            }
            return glib::Propagation::Stop;
        }
        if ctrl_alt && matches!(key, gdk::Key::p | gdk::Key::P) {
            if let Some(shell) = key_shell.upgrade() {
                glib::idle_add_local_once(move || {
                    shell.borrow_mut().pin_open_panel();
                });
            }
            return glib::Propagation::Stop;
        }
        if ctrl_alt && key == gdk::Key::Right {
            if let Some(shell) = key_shell.upgrade() {
                glib::idle_add_local_once(move || {
                    shell.borrow_mut().nudge_dock(1);
                });
            }
            return glib::Propagation::Stop;
        }
        if ctrl_alt && key == gdk::Key::Left {
            if let Some(shell) = key_shell.upgrade() {
                glib::idle_add_local_once(move || {
                    shell.borrow_mut().nudge_dock(-1);
                });
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    win.add_controller(keys);

    let Some(mut pump) = shell.borrow_mut().take_pump() else {
        return;
    };

    // Drain tray actions on the GLib main loop.
    let tray_shell = Rc::downgrade(shell);
    glib::MainContext::default().spawn_local(async move {
        while let Some(action) = pump.tray.next().await {
            let Some(shell) = tray_shell.upgrade() else {
                break;
            };
            shell.borrow_mut().on_tray_action(action);
        }
    });

    // Drain single-instance messages on the GLib main loop.
    if let Some(mut messages) = pump.instance.take() {
        let inst_shell = Rc::downgrade(shell);
        glib::MainContext::default().spawn_local(async move {
            while let Some(message) = messages.next().await {
                let Some(shell) = inst_shell.upgrade() else {
                    break;
                };
                shell.borrow_mut().on_instance_message(message);
            }
        });
    }

    // Drain NSH host events on the GLib main loop.
    if let Some(mut events) = pump.events.take() {
        let nsh_shell = Rc::downgrade(shell);
        glib::MainContext::default().spawn_local(async move {
            while let Some(event) = events.next().await {
                let Some(shell) = nsh_shell.upgrade() else {
                    break;
                };
                shell.borrow_mut().on_nsh_event(event);
            }
        });
        // A bundle that loads but never mounts would leave a blank window: demand a first
        // `ada.state` post and show the error without one.
        let ready_shell = Rc::downgrade(shell);
        glib::timeout_add_local_once(nsh::READY_TIMEOUT, move || {
            if let Some(shell) = ready_shell.upgrade() {
                shell.borrow_mut().check_ready_timeout();
            }
        });
    }
}

/// Creates the GTK4 application/window and runs the shell loop.
pub(crate) fn run(startup: super::Startup) {
    let super::Startup {
        data,
        instance,
        look,
        settings,
        started,
    } = startup;
    let app = gtk4::Application::builder()
        .application_id("dev.ada.views")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    let startup = std::cell::RefCell::new(Some((data, instance, look, settings)));
    let shell_slot: std::rc::Rc<RefCell<Option<Rc<RefCell<ui::Shell>>>>> = std::rc::Rc::default();
    let shell_activate = std::rc::Rc::clone(&shell_slot);
    app.connect_activate(move |app| {
        if let Some((data, instance, look, settings)) = startup.borrow_mut().take() {
            let (width, height) = crate::window::default_size();
            let (min_width, min_height) = crate::window::min_size();
            let window = gtk4::ApplicationWindow::builder()
                .application(app)
                .title(crate::window::title(&nsh::start_locale(&look.language)))
                .default_width(width)
                .default_height(height)
                .build();
            window.set_size_request(min_width, min_height);
            window.set_decorated(false);
            if crate::settings::start_maximized(&settings) {
                window.maximize();
            }
            let window = Window::new(app.clone(), window);
            let shell = ui::Shell::new(data, instance, window);
            shell.borrow().platform_window().present();
            *shell_activate.borrow_mut() = Some(shell);
            eprintln!(
                "ADA window-created: {} ms (first mapped frame measured externally)",
                started.elapsed().as_millis()
            );
        } else if let Some(shell) = shell_activate.borrow().as_ref() {
            shell.borrow_mut().show_window();
        }
    });
    let shell_shutdown = std::rc::Rc::clone(&shell_slot);
    app.connect_shutdown(move |_| {
        if let Some(shell) = shell_shutdown.borrow_mut().take() {
            shell.borrow_mut().cleanup();
        }
    });
    let _exit = app.run_with_args(&Vec::<String>::new());
    crate::engine_lifecycle::shared().finish_close();
    crate::debug::stop();
}
