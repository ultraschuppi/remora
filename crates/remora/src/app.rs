//! The native window: turns window events into commands and terminal input, and draws.

use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, ModifiersState};
use winit::window::{UserAttentionType, Window, WindowId};

use crate::control::{Cmd, Control};
use crate::gpu::WindowGpu;
use crate::hub::{Hub, Request};
use crate::keys;
use crate::scenario::Scenario;
use crate::server::{self, Web};
use crate::session::{Clock, State};
use crate::ui::{Mode, BACKDROP};

struct App {
    ctl: Control,
    gpu: Option<WindowGpu>,
    web: Option<Arc<Web>>,
    mods: ModifiersState,
    mouse: (f32, f32),
    /// What to start once the window exists.
    command: Vec<String>,
    scenario: Option<Scenario>,
    scripted: bool,
    /// Whether to start again what ran last time, and to remember what runs now.
    restore: bool,
    /// The cell where the mouse button went down in the terminal in focus.
    drag_from: Option<(u16, u16)>,
    /// The window's current name, and whether the user is in it.
    title: String,
    focused: bool,
    /// Where the input method was last told the cursor is.
    ime_area: Option<(f32, f32, f32, f32)>,
}

impl App {
    fn redraw(&self) {
        if let Some(gpu) = &self.gpu {
            gpu.window.request_redraw();
        }
    }

    fn size(&self) -> (f32, f32) {
        self.gpu.as_ref().map(|g| g.size()).unwrap_or((1.0, 1.0))
    }

    /// Gives every pty session the grid that fits the window when in focus.
    fn fit(&mut self) {
        self.ctl.fitted();
        if let Some(gpu) = &self.gpu {
            let (w, h) = gpu.size();
            let r = &gpu.renderer;
            self.ctl.fit(w, |ui, vw, items| {
                (ui.grids(r, vw, h, items), ui.grid(r, vw, h))
            });
        }
        self.redraw();
    }

    fn apply(&mut self, cmd: Cmd) {
        let (w, h) = self.size();
        self.ctl.apply(cmd, w, h);
        if let Some(url) = self.ctl.link.take() {
            if let Err(e) = crate::control::open_link(&url) {
                self.ctl.ui.message = Some(e);
            }
        }
        // Side by side or not, and which terminals: each gets the grid it is shown with.
        // A window that still changes size does that itself once it stands still.
        if self.ctl.fit_in(self.ctl.hub.clock.now()).is_none() {
            self.fit();
        }
        self.redraw();
    }

    fn copy(&mut self) {
        self.apply(Cmd::Copy);
        if let Some(text) = self.ctl.copied.take() {
            let _ = arboard::Clipboard::new().and_then(|mut c| c.set_text(text));
        }
    }

    /// Tells the input method where the cursor is, so its window (dictation's microphone)
    /// sits beside it. Called with every frame, as it is wanted before the first word. With
    /// no terminal in focus, that is the bottom line.
    fn place_ime(&mut self) {
        let Some(gpu) = self.gpu.as_ref() else {
            return;
        };
        let area = self.ctl.ime_area().unwrap_or_else(|| {
            let line = 20.0 * self.ctl.ui.scale;
            (line, gpu.size().1 - 2.0 * line, line / 2.0, line)
        });
        if self.ime_area == Some(area) {
            return;
        }
        self.ime_area = Some(area);
        let (x, y, w, h) = area;
        gpu.window.set_ime_cursor_area(
            winit::dpi::PhysicalPosition::new(x, y),
            winit::dpi::PhysicalSize::new(w, h),
        );
    }

    fn set_zoom(&mut self, zoom: f32) {
        self.ctl.set_zoom(zoom.clamp(0.5, 4.0));
        self.fit();
    }

    /// Keys that work in both modes. Returns true when the key was used.
    fn shortcut(&mut self, event: &winit::event::KeyEvent) -> bool {
        // An open line takes every key; Ctrl+V, Ctrl+Shift+V or Cmd+V paste into it.
        if self.ctl.ui.input.is_some() {
            let paste = matches!(&event.logical_key, Key::Character(s) if s.eq_ignore_ascii_case("v"))
                && (self.mods.control_key()
                    || (self.mods.super_key() && cfg!(target_os = "macos")));
            if paste {
                if let Ok(text) = arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                    self.ctl.ui.paste(&text);
                }
                return true;
            }
            self.apply(keys::line_cmd(&event.logical_key, self.mods.shift_key()));
            return true;
        }
        let key = &event.logical_key;
        let ctrl = self.mods.control_key();
        let ctrl_shift = ctrl && self.mods.shift_key();
        let cmd = self.mods.super_key() && cfg!(target_os = "macos");
        if let Some(cmd) = keys::global_cmd(event, self.mods) {
            self.apply(cmd);
            return true;
        }
        let Key::Character(s) = key else {
            return false;
        };
        let focus = self.ctl.ui.mode == Mode::Focus;
        match s.to_lowercase().as_str() {
            "o" if ctrl_shift => {
                if let Some(link) = self.ctl.browser_link(self.web.as_deref()) {
                    server::open_in_browser(&link);
                }
                self.redraw();
            }
            "c" if (ctrl_shift || cmd) && focus => self.copy(),
            "v" if (ctrl_shift || cmd) && focus => {
                if let Some(session) = self.ctl.selected() {
                    match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                        Ok(text) => session.paste(&text),
                        // No text, an image say: send Ctrl+V, and Claude Code reads
                        // the image from the clipboard itself.
                        Err(_) => session.write(b"\x16"),
                    }
                }
            }
            "=" | "+" if ctrl || cmd => self.set_zoom(self.ctl.ui.zoom * 1.1),
            // Ctrl+- is also a terminal control key; the app takes it for zoom.
            "-" | "_" if (ctrl && !self.mods.alt_key()) || cmd => {
                self.set_zoom(self.ctl.ui.zoom / 1.1)
            }
            "0" if ctrl || cmd => self.set_zoom(1.0),
            _ => return false,
        }
        true
    }
}

impl ApplicationHandler<()> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        #[cfg(target_os = "macos")]
        crate::dictation::name_process();
        let attrs = Window::default_attributes()
            .with_title("remora")
            .with_inner_size(winit::dpi::LogicalSize::new(1200.0, 760.0))
            .with_window_icon(icon(32));
        // The taskbar takes the large icon; the title bar the small one.
        #[cfg(windows)]
        let attrs = {
            use winit::platform::windows::WindowAttributesExtWindows;
            attrs.with_taskbar_icon(icon(64))
        };
        let window = Arc::new(event_loop.create_window(attrs).expect("a window"));
        // Text from input methods: the system's dictation, and composed characters.
        window.set_ime_allowed(true);
        #[cfg(target_os = "macos")]
        crate::dictation::let_dictation_in();
        #[cfg(target_os = "macos")]
        crate::dock::show_icon();
        self.ctl.set_scale(window.scale_factor() as f32);
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(event_loop.owned_display_handle()),
        ));
        match pollster::block_on(WindowGpu::new(window, instance)) {
            Ok(gpu) => self.gpu = Some(gpu),
            Err(e) => {
                eprintln!("remora: {e}");
                event_loop.exit();
                return;
            }
        }
        self.fit();
        self.scripted = self.scenario.is_some();
        if let Some(scenario) = self.scenario.take() {
            scenario.play_live(&self.ctl.hub);
        } else {
            // With no program named, pick up what ran when remora was last closed;
            // after a restart of a run without that list, what it handed over (#186).
            match server::pick_up(&self.ctl.hub, self.restore) {
                Ok(Some(said)) => {
                    eprintln!("remora: {said}");
                    self.ctl.hub.set_handover_note(said);
                }
                Ok(None) => {}
                Err(e) => eprintln!("remora: {e}"),
            }
            // Only a program named on the command line starts on its own. Otherwise the
            // board shows the start folder's worktree, and the user starts what they want.
            if !self.command.is_empty() {
                if let Err(e) = self.ctl.hub.spawn(&self.command, None) {
                    eprintln!("remora: {e}");
                    event_loop.exit();
                    return;
                }
            }
        }
        if !self.scripted {
            self.ctl.keep_settings();
            self.ctl.hub.watch_places();
            self.ctl.hub.watch_updates();
            // Once, after a restart into a newer remora: what came in.
            if let Some(news) = crate::update::news_since_last_run() {
                self.ctl.ui.message = Some(news);
            }
            // A line that was open when remora restarted, with what was typed in it.
            if let Ok(dir) = crate::server::state_dir() {
                self.ctl.restore_line(&dir.join("line.json"));
            }
        }
        self.ctl.refresh();
        self.ctl.sync();
    }

    fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. }) {
            self.redraw();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // The user said to quit, or a restart they asked for may happen now.
        // Once decided, no terminal starts any more (#174).
        if self.ctl.quit || self.ctl.hub.decide_restart() {
            event_loop.exit();
            return;
        }
        if self.ctl.fit_in(self.ctl.hub.clock.now()) == Some(0) {
            self.fit();
        }
        let waiting = self.ctl.hub.restart_waiting();
        if waiting {
            // A restart waits for calm, then counts down in the header.
            self.ctl.refresh();
        }
        let hub = &self.ctl.hub;
        if self.ctl.animating(hub.clock.now()) {
            self.redraw();
            event_loop.set_control_flow(ControlFlow::Poll);
        } else if let Some(ms) = self.ctl.fit_in(hub.clock.now()) {
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + Duration::from_millis(ms),
            ));
        } else if waiting {
            // Look again soon, so the countdown ticks and the restart comes on time.
            self.redraw();
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + Duration::from_millis(500),
            ));
        } else if hub.list().iter().any(|s| s.state() == State::Working) {
            // "Working" ends by time alone, so look again soon.
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + Duration::from_millis(300),
            ));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, _: ()) {
        // What the command line asked of the window.
        for request in self.ctl.hub.take_requests() {
            match request {
                Request::Focus(id) => {
                    self.ctl.focus(id);
                }
                Request::Overview => self.ctl.set_mode(Mode::Overview),
                Request::Next => self.apply(Cmd::Next),
            }
        }
        // Outside the window too: its name counts who waits, and it asks for attention
        // when one more does while the user is elsewhere.
        let (title, more) = self.ctl.attention();
        if let Some(gpu) = &self.gpu {
            if title != self.title {
                gpu.window.set_title(&title);
                self.title = title;
            }
            if more && !self.focused {
                gpu.window
                    .request_user_attention(Some(UserAttentionType::Informational));
            }
        }
        // A session changed. When the program named on the command line has ended, so
        // does the app; otherwise the board stays until the user closes it.
        if self.ctl.reap() && !self.command.is_empty() && self.gpu.is_some() {
            event_loop.exit();
        }
        self.redraw();
    }

    fn window_event(&mut self, _event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            // Asks first when agents are in a turn; `about_to_wait` closes once allowed.
            WindowEvent::CloseRequested => self.apply(Cmd::Quit),
            WindowEvent::Focused(focused) => self.focused = focused,
            WindowEvent::Resized(size) => {
                if let Some(gpu) = &mut self.gpu {
                    gpu.resize(size.width, size.height);
                }
                self.ctl.window_resized(self.ctl.hub.clock.now());
                self.redraw();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.ctl.set_scale(scale_factor as f32);
                // The window's new size comes in an event of its own, after this one.
                self.ctl.window_resized(self.ctl.hub.clock.now());
                self.redraw();
            }
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::CursorMoved { position, .. } => {
                self.mouse = (position.x as f32, position.y as f32);
                // Dragging marks text, from where the button went down to here.
                if let (Some((r1, c1)), Some((r2, c2))) = (
                    self.drag_from,
                    self.ctl.cell_at(self.mouse.0, self.mouse.1, self.size().0),
                ) {
                    if (r1, c1) != (r2, c2) || self.ctl.ui.selection.is_some() {
                        self.apply(Cmd::Select(r1, c1, r2, c2));
                    }
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                self.ctl.key_pressed();
                self.apply(Cmd::Click(self.mouse.0, self.mouse.1));
                self.drag_from = self.ctl.cell_at(self.mouse.0, self.mouse.1, self.size().0);
            }
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                // Ctrl+click (Cmd+click on macOS) without a drag opens a link there.
                let here = self.ctl.cell_at(self.mouse.0, self.mouse.1, self.size().0);
                let held = self.mods.control_key() || self.mods.super_key();
                if let (true, Some(from), true) = (held, self.drag_from, self.drag_from == here) {
                    self.apply(Cmd::Link(from.0, from.1));
                }
                self.drag_from = None;
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y * 3.0,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 20.0,
                };
                let lines = lines.round() as i32;
                // The terminal under the mouse turns, in whichever view it is.
                let (x, y) = self.mouse;
                let (w, h) = self.size();
                self.ctl.wheel(x, y, w, h, lines);
                self.redraw();
            }
            WindowEvent::Ime(ime) => {
                match ime {
                    Ime::Commit(text) => {
                        self.ctl.ime_commit(&text);
                    }
                    Ime::Preedit(text, _) => self.ctl.ime_preedit(&text),
                    Ime::Enabled | Ime::Disabled => self.ctl.ime_preedit(""),
                }
                self.redraw();
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                // Typing into a terminal counts too: a restart when idle waits for calm.
                self.ctl.key_pressed();
                // While an input method composes, the keys are its own.
                if self.ctl.ui.preedit.is_some() {
                    return;
                }
                // A question takes the next key, and nothing else acts on it (#185).
                if self.ctl.ui.asking() && self.ctl.ui.input.is_none() {
                    if !keys::is_modifier(&event.logical_key) {
                        self.apply(keys::answer_cmd(&event, self.mods));
                    }
                    return;
                }
                if self.shortcut(&event) {
                    return;
                }
                if self.ctl.ui.mode == Mode::Overview || self.ctl.ui.asking() {
                    self.apply(keys::overview_cmd(
                        &event.logical_key,
                        self.mods.shift_key(),
                    ));
                    return;
                }
                // Ctrl+C copies while something is marked, as terminals on Windows do.
                let is_c =
                    matches!(&event.logical_key, Key::Character(s) if s.eq_ignore_ascii_case("c"));
                if is_c && self.mods.control_key() && self.ctl.ui.selection.is_some() {
                    self.copy();
                    return;
                }
                let Some(session) = self.ctl.selected() else {
                    return;
                };
                let app_cursor = session.with_screen(|s| s.application_cursor());
                if let Some(bytes) = keys::encode(&event, self.mods, app_cursor) {
                    self.ctl.ui.selection = None;
                    session.scroll(i32::MIN / 2);
                    session.write(&bytes);
                }
            }
            WindowEvent::RedrawRequested => {
                let list = self.ctl.hub.list();
                let now = self.ctl.hub.clock.now();
                let ctl = &mut self.ctl;
                if let Some(gpu) = &mut self.gpu {
                    let start = std::time::Instant::now();
                    gpu.frame(BACKDROP, |r| ctl.draw(r, &list, now));
                    let ms = start.elapsed().as_secs_f32() * 1000.0;
                    self.ctl.hub.frame_drawn(ms);
                }
                self.place_ime();
            }
            _ => {}
        }
    }
}

/// Opens the window and runs until it closes or the last session ends. With a scenario the
/// sessions are scripted and the window starts in the overview.
/// remora's icon (`icon.rs`) at `size` pixels, as the window system takes it.
fn icon(size: u32) -> Option<winit::window::Icon> {
    winit::window::Icon::from_rgba(crate::icon::pixels(size), size, size).ok()
}

pub fn run(
    command: &[String],
    with_web: bool,
    port: Option<u16>,
    scenario: Option<Scenario>,
    restore: bool,
    all_worktrees: bool,
    held: Option<&server::StateLock>,
) -> Result<(), String> {
    let event_loop = EventLoop::<()>::with_user_event()
        .build()
        .map_err(|e| format!("no event loop: {e}"))?;
    let proxy = event_loop.create_proxy();
    let hub = Hub::with_hooks(Clock::real(), move || {
        let _ = proxy.send_event(());
    });
    hub.set_all_worktrees(all_worktrees);
    let web = match with_web {
        // A port asked for that is taken stops remora; the default falls back to any.
        true => match server::start_on_in(
            hub.clone(),
            port,
            // A scenario's terminals are made up: no outside address, no kept key.
            server::state_dir()
                .ok()
                .filter(|_| scenario.is_none())
                .as_deref(),
        ) {
            Ok(web) => {
                println!(
                    "web view on 127.0.0.1:{}   (Ctrl+Shift+O opens the selected terminal)",
                    web.port
                );
                // A scenario's terminals are made up: `remora ctl` stays with the real one.
                if scenario.is_none() {
                    if let Err(e) = web.register() {
                        eprintln!("remora: remora ctl will not find this window: {e}");
                    }
                }
                Some(web)
            }
            Err(e) if port.is_some() => return Err(e),
            Err(e) => {
                eprintln!("remora: no web view: {e}");
                None
            }
        },
        false => None,
    };
    // On the board; inside the terminal only of a program named on the command line.
    let mode = if command.is_empty() || scenario.is_some() {
        Mode::Overview
    } else {
        Mode::Focus
    };
    let mut app = App {
        ctl: Control::new(hub, mode),
        gpu: None,
        web,
        mods: ModifiersState::empty(),
        mouse: (0.0, 0.0),
        command: command.to_vec(),
        scenario,
        scripted: false,
        restore: restore && command.is_empty(),
        drag_from: None,
        title: "remora".into(),
        focused: true,
        ime_area: None,
    };
    app.ctl.ui.browser_key = app.web.is_some();
    let hub = app.ctl.hub.clone();
    let web = app.web.clone();
    hub.set_has_window();
    let result = event_loop
        .run_app(&mut app)
        .map_err(|e| format!("event loop: {e}"));
    let restart = hub.restarting();
    // Closed by the user (or by the system, as at a logout), not ended by itself.
    let by_user = app.ctl.quit;
    // Quitting is decided as a restart is: no terminal starts from here on (#180). What
    // asks the user first (an agent mid-turn) was asked before the loop ended.
    if !restart {
        // No remora stays behind unseen once its window is gone, whatever it waits for.
        crate::signals::end_within(crate::signals::QUIT_LIMIT);
        // A remora opened again meanwhile waits for the state folder.
        if let Some(held) = held {
            held.note_quitting();
        }
        hub.decide_quit();
    }
    // The window goes now: it must not seem to hang while the programs end. Hidden
    // first: dropping it alone left it on screen until remora ended.
    if let Some(gpu) = &app.gpu {
        gpu.window.set_visible(false);
    }
    app.gpu = None;
    if let Some(web) = web {
        web.unregister();
        // Both ports free before the next remora asks for them (#172), and no request
        // still comes in when the list is saved (#174).
        web.close();
    }
    if restart {
        // What was being typed in remora's own line comes back after the restart.
        if let Ok(dir) = crate::server::state_dir() {
            app.ctl.save_line(&dir.join("line.json"));
        }
    }
    // Saved before the programs end, so that they come back (#180).
    use crate::hub::Ending;
    hub.save_at_end(match (restart, by_user) {
        (true, _) => Ending::Restart,
        (false, true) => Ending::Asked,
        // The program named on the command line ended, or the window could not open.
        (false, false) => Ending::ByItself,
    });
    if by_user && !restart {
        // Counted anew once the list is saved.
        crate::signals::end_within(crate::signals::QUIT_LIMIT);
    }
    hub.end_terminals(|| crate::hub::END_WAIT, || crate::hub::SETTLE, |_, _| {});
    hub.cleanup();
    if restart {
        server::start_successor(hub.hands_over())?;
    }
    result
}
