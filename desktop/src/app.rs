use crate::custom_event::{OpenType, RuffleEvent};
use crate::gui::{GuiController, MENU_HEIGHT};
use crate::player::{LaunchOptions, PlayerController};
use crate::preferences::GlobalPreferences;
use crate::util::{
    get_screen_size, winit_input_to_ruffle_key_descriptor, winit_to_ruffle_text_control,
};
use anyhow::Error;
use gilrs::{Event, EventType, Gilrs};
use ruffle_core::FloatDuration;
use ruffle_core::PlayerEvent;
use ruffle_core::events::{ImeEvent, ImeNotification, PlayerNotification};
use ruffle_core::swf::HeaderExt;
use ruffle_frontend_utils::content::ContentDescriptor;
use ruffle_render::backend::ViewportDimensions;
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize, Size};
use winit::event::{ElementState, Ime, KeyEvent, Modifiers, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Fullscreen, Icon, WindowAttributes, WindowId};

/// Р Р°Р·РјРµСЂ В«РіРѕСЂСЏС‡РµР№ Р·РѕРЅС‹В» РІС‹С…РѕРґР° РІ РїСЂР°РІРѕРј РІРµСЂС…РЅРµРј СѓРіР»Сѓ (РІ Р»РѕРіРёС‡РµСЃРєРёС… С‚РѕС‡РєР°С…).
const EXIT_HOTSPOT_WIDTH: f64 = 420.0;
const EXIT_HOTSPOT_HEIGHT: f64 = 64.0;

struct MainWindow {
    preferences: GlobalPreferences,
    gui: GuiController,
    player: PlayerController,
    minimized: bool,
    /// Set from `WindowEvent::Occluded`, which winit only reports on macOS and X11
    /// (and on X11 only without a compositor). Always false elsewhere.
    occluded: bool,
    mouse_pos: PhysicalPosition<f64>,

    /// Whether `mouse_pos` changed since the last `MouseMove` sent to the player.
    /// Moves are coalesced, so that a movie with slow mouse handlers sees only
    /// the latest position instead of every move queued while it was busy.
    mouse_move_pending: bool,

    /// РљСѓСЂСЃРѕСЂ РІ Р»РµРІРѕРј РІРµСЂС…РЅРµРј СѓРіР»Сѓ вЂ” РїРѕРєР°Р·Р°С‚СЊ РєРЅРѕРїРєРё РІС‹С…РѕРґР°.
    hotspot: bool,
    /// РџРѕРєР°Р·Р°С‚СЊ РѕРєРЅРѕ РїСЂРё РїРµСЂРІРѕРј Р¶Рµ С†РёРєР»Рµ РѕР±СЂР°Р±РѕС‚РєРё СЃРѕР±С‹С‚РёР№.
    pending_show: bool,
    /// РџРµСЂРІС‹Р№ РіРµР№РјРїР°Рґ, РЅР° РєРѕС‚РѕСЂРѕРј РїРѕСЏРІРёР»Р°СЃСЊ Р°РєС‚РёРІРЅРѕСЃС‚СЊ.
    active_gamepad: Option<gilrs::GamepadId>,
    last_stick_tick: Instant,
    /// Перевести курсор на выделенную плитку каталога после навигации крестовиной.
    center_cursor_on_tile: bool,
    /// Нажатие геймпадом ушло в интерфейс egui (клик мышью), а не в ролик.
    gamepad_click_consumed: bool,

    modifiers: Modifiers,
    min_window_size: LogicalSize<u32>,
    max_window_size: PhysicalSize<u32>,
    no_gui: bool,
    preferred_width: Option<f64>,
    preferred_height: Option<f64>,
    start_fullscreen: bool,
    loaded: LoadingState,
    time: Instant,
    next_frame_time: Option<Instant>,
    event_loop_proxy: EventLoopProxy<RuffleEvent>,
}

impl MainWindow {
    pub fn window_event(&mut self, event_loop: &ActiveEventLoop, event: WindowEvent) {
        if matches!(event, WindowEvent::RedrawRequested) {
            // Don't render when nobody can see the result: while minimized, the
            // surface also keeps the size it had before, as `GuiController::resize`
            // refuses to reconfigure it to a zero size.
            if !self.minimized && !self.occluded {
                self.gui.render(self.player.get(), self.hotspot);
            }

            // Important that we return here, or we'll get a feedback loop with egui
            // (winit says redraw, egui hears redraw and says redraw, we hear redraw and tell winit to redraw...)
            return;
        }

        if self.gui.handle_event(&event) {
            // Event consumed by GUI.
            return;
        }
        match event {
            WindowEvent::CloseRequested => {
                event_loop.exit();
            }
            WindowEvent::Resized(size) => {
                // How minimizing shows up on Windows; winit still has no
                // `WindowEvent::Minimize`. (`Window::is_minimized` does exist by
                // now, but it has to be polled, and it wouldn't tell us anything
                // new: macOS reports minimized windows as occluded instead, and
                // on Wayland it always returns `None`.)
                self.minimized = size.width == 0 && size.height == 0;

                if let Some(mut player) = self.player.get() {
                    let viewport_scale_factor = self.gui.window().scale_factor();
                    player.set_viewport_dimensions(ViewportDimensions {
                        width: size.width,
                        height: size.height.saturating_sub(self.gui.height_offset() as u32),
                        scale_factor: viewport_scale_factor,
                    });
                }
                self.gui.window().request_redraw();
                if matches!(self.loaded, LoadingState::WaitingForResize) {
                    self.loaded = LoadingState::Loaded;
                }
            }
            WindowEvent::Occluded(occluded) => {
                self.occluded = occluded;
                if !occluded {
                    // Nothing repaints us on its own if the movie is paused.
                    self.gui.window().request_redraw();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                // В«Р“РѕСЂСЏС‡РёР№ СѓРіРѕР»В» РІ РїСЂР°РІРѕРј РІРµСЂС…РЅРµРј СѓРіР»Сѓ: РїРѕРєР°Р·С‹РІР°РµРј РєРЅРѕРїРєРё РІС‹С…РѕРґР°.
                let scale = self.gui.window().scale_factor();
                let size = self.gui.window().inner_size();
                let hotspot_left =
                    (size.width as f64 - EXIT_HOTSPOT_WIDTH * scale).max(0.0);
                let in_hotspot =
                    position.x >= hotspot_left && position.y <= EXIT_HOTSPOT_HEIGHT * scale;
                if in_hotspot != self.hotspot {
                    self.hotspot = in_hotspot;
                    self.gui.window().request_redraw();
                }

                if self.gui.is_context_menu_visible() {
                    return;
                }

                // This is needed because some platforms (like macOS)
                // will fire this event at the same time as WindowEvent::MouseInput,
                // which may cause inaccurate behavior in the movie
                if position == self.mouse_pos {
                    return;
                }

                self.mouse_pos = position;

                // We can't handle mouse move here, doing so would put Ruffle in
                // a busy loop processing every queued CursorMoved event. Flash
                // Player does not queue mouse moves and instead skips them
                // if they happen when the movie is busy.
                self.mouse_move_pending = true;
            }
            WindowEvent::DroppedFile(file) => {
                if let Some(content_descriptor) = ContentDescriptor::new_local(&file, None) {
                    self.gui.create_movie(
                        &mut self.player,
                        LaunchOptions::from(&self.preferences),
                        content_descriptor,
                    );
                }
            }
            WindowEvent::Focused(true) => {
                self.handle_player_event(PlayerEvent::FocusGained);
            }
            WindowEvent::Focused(false) => {
                self.handle_player_event(PlayerEvent::FocusLost);
            }
            WindowEvent::MouseInput { button, state, .. } => {
                if self.gui.is_context_menu_visible() {
                    return;
                }

                use ruffle_core::events::MouseButton as RuffleMouseButton;
                use winit::event::MouseButton;
                let (x, y) = self.gui.window_to_movie_position(self.mouse_pos);
                let button = match button {
                    MouseButton::Left => RuffleMouseButton::Left,
                    MouseButton::Right => RuffleMouseButton::Right,
                    MouseButton::Middle => RuffleMouseButton::Middle,
                    _ => RuffleMouseButton::Unknown,
                };
                let event = match state {
                    // TODO We should get information about click index from the OS,
                    //   but winit does not support that yet.
                    ElementState::Pressed => PlayerEvent::MouseDown {
                        x,
                        y,
                        button,
                        index: None,
                    },
                    ElementState::Released => PlayerEvent::MouseUp { x, y, button },
                };
                let handled = self.handle_player_event(event);
                if !handled && state == ElementState::Pressed && button == RuffleMouseButton::Right
                {
                    // Show context menu.
                    if let Some(mut player) = self.player.get() {
                        let context_menu = player.prepare_context_menu();

                        // MouseUp event will be ignored when the context menu is shown,
                        // but it has to be dispatched when the menu closes.
                        let close_event = PlayerEvent::MouseUp {
                            x,
                            y,
                            button: RuffleMouseButton::Right,
                        };
                        self.gui.show_context_menu(context_menu, close_event);
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if self.gui.is_context_menu_visible() {
                    return;
                }

                use ruffle_core::events::MouseWheelDelta;
                use winit::event::MouseScrollDelta;
                let delta = match delta {
                    MouseScrollDelta::LineDelta(_, dy) => MouseWheelDelta::Lines(dy.into()),
                    MouseScrollDelta::PixelDelta(pos) => MouseWheelDelta::Pixels(pos.y),
                };
                let event = PlayerEvent::MouseWheel { delta };
                self.handle_player_event(event);
            }
            WindowEvent::CursorEntered { .. } => {
                if let Some(mut player) = self.player.get() {
                    player.set_mouse_in_stage(true);
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if self.hotspot {
                    self.hotspot = false;
                    self.gui.window().request_redraw();
                }
                // The movie has to see the latest position while the mouse
                // is still in the stage.
                self.flush_mouse_move();
                if let Some(mut player) = self.player.get() {
                    player.set_mouse_in_stage(false);
                }
                self.handle_player_event(PlayerEvent::MouseLeave);
            }
            WindowEvent::ModifiersChanged(new_modifiers) => {
                self.modifiers = new_modifiers;
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if self.gui.is_context_menu_visible() {
                    return;
                }

                // Esc РІРѕ РІСЂРµРјСЏ РёРіСЂС‹ вЂ” РІРµСЂРЅСѓС‚СЊСЃСЏ РІ РєР°С‚Р°Р»РѕРі.
                if let KeyEvent {
                    state: ElementState::Pressed,
                    logical_key: Key::Named(NamedKey::Escape),
                    ..
                } = event
                {
                    if self.player.get().is_some() {
                        let _ = self.event_loop_proxy.send_event(RuffleEvent::CloseFile);
                    }
                }

                let key = winit_input_to_ruffle_key_descriptor(&event);
                match event.state {
                    ElementState::Pressed => {
                        self.handle_player_event(PlayerEvent::KeyDown { key });
                        if let Some(control_code) =
                            winit_to_ruffle_text_control(&event, self.modifiers)
                        {
                            self.handle_player_event(PlayerEvent::TextControl {
                                code: control_code,
                            });
                        } else if let Some(text) = event.text {
                            for codepoint in text.chars() {
                                self.handle_player_event(PlayerEvent::TextInput { codepoint });
                            }
                        }
                    }
                    ElementState::Released => {
                        self.handle_player_event(PlayerEvent::KeyUp { key });
                    }
                };
            }
            WindowEvent::Ime(ime) => match ime {
                Ime::Enabled => {}
                Ime::Preedit(text, cursor) => {
                    self.handle_player_event(PlayerEvent::Ime(ImeEvent::Preedit(text, cursor)));
                }
                Ime::Commit(text) => {
                    self.handle_player_event(PlayerEvent::Ime(ImeEvent::Commit(text)));
                }
                Ime::Disabled => {}
            },
            _ => (),
        }
    }

    fn on_metadata(&mut self, swf_header: HeaderExt) {
        let height_offset = if self.gui.window().fullscreen().is_some() || self.no_gui {
            0.0
        } else {
            MENU_HEIGHT as f64
        };

        // To prevent issues like waiting on resize indefinitely (#11364) or desyncing the window state on Windows,
        // do not resize while window is maximized.
        // В полноэкранном режиме (settings.ini) окно не подгоняем под размер ролика:
        // оно остаётся на весь экран, а ролик растягивается по режиму масштабирования.
        let should_resize = !self.gui.window().is_maximized() && !self.start_fullscreen;

        let (viewport_size, state) = if should_resize {
            let movie_width = swf_header.stage_size().width().to_pixels();
            let movie_height = swf_header.stage_size().height().to_pixels();

            let window_size: Size = match (self.preferred_width, self.preferred_height) {
                (None, None) => LogicalSize::new(movie_width, movie_height + height_offset).into(),
                (Some(width), None) => {
                    let scale = width / movie_width;
                    let height = movie_height * scale;
                    PhysicalSize::new(
                        width.max(1.0),
                        height.max(1.0) + height_offset * self.gui.window().scale_factor(),
                    )
                    .into()
                }
                (None, Some(height)) => {
                    let scale = height / movie_height;
                    let width = movie_width * scale;
                    PhysicalSize::new(
                        width.max(1.0),
                        height.max(1.0) + height_offset * self.gui.window().scale_factor(),
                    )
                    .into()
                }
                (Some(width), Some(height)) => PhysicalSize::new(
                    width.max(1.0),
                    height.max(1.0) + height_offset * self.gui.window().scale_factor(),
                )
                .into(),
            };

            let window_size = Size::clamp(
                window_size,
                self.min_window_size.into(),
                self.max_window_size.into(),
                self.gui.window().scale_factor(),
            );

            let viewport_size = self.gui.window().inner_size();
            let mut window_resize_denied = false;

            if let Some(new_viewport_size) = self.gui.window().request_inner_size(window_size) {
                if new_viewport_size != viewport_size {
                    self.gui.resize(new_viewport_size);
                } else {
                    tracing::warn!("Unable to resize window");
                    window_resize_denied = true;
                }
            }

            let viewport_size = self.gui.window().inner_size();

            // On X11 (and possibly other platforms), the window size is not updated immediately.
            // On a successful resize request, wait for the window to be resized to the requested size
            // before we start running the SWF (which can observe the viewport size in "noScale" mode)
            let state = if !window_resize_denied && window_size != viewport_size.into() {
                LoadingState::WaitingForResize
            } else {
                LoadingState::Loaded
            };

            (viewport_size, state)
        } else {
            (self.gui.window().inner_size(), LoadingState::Loaded)
        };

        self.loaded = state;

        self.gui.window().set_fullscreen(if self.start_fullscreen {
            Some(Fullscreen::Borderless(None))
        } else {
            None
        });
        self.gui.window().set_visible(true);

        let viewport_scale_factor = self.gui.window().scale_factor();
        if let Some(mut player) = self.player.get() {
            player.set_viewport_dimensions(ViewportDimensions {
                width: viewport_size.width,
                height: viewport_size.height - (height_offset * viewport_scale_factor) as u32,
                scale_factor: viewport_scale_factor,
            });
        }
    }

    fn about_to_wait(&mut self, gilrs: Option<&mut Gilrs>) {
        if self.pending_show {
            self.pending_show = false;
            self.gui.window().set_visible(true);
            self.gui.window().request_redraw();
        }

        // When we don't have any more pending events, flush any pending mouse
        // moves, so that they can get coalesced properly.
        self.flush_mouse_move();

        if let Some(gilrs) = gilrs {
            let mut events = Vec::new();
            while let Some(event) = gilrs.next_event() {
                events.push(event);
            }
            for event in events {
                self.handle_gamepad_event(gilrs, event);
            }
            self.update_gamepad_stick(gilrs);
        }

        // Навигация крестовиной в каталоге: подводим настоящий курсор к центру
        // выделенной плитки (после перерисовки каталога её прямоугольник известен).
        if self.center_cursor_on_tile
            && let Some(position) = self.gui.catalog_focus_selected()
        {
            self.mouse_pos = position;
            self.center_cursor_on_tile = false;
        }

        // Core loop
        // [NA] This used to be called `MainEventsCleared`, but I think the behaviour is different now.
        // We should look at changing our tick to happen somewhere else if we see any behavioural problems.
        if matches!(self.loaded, LoadingState::Loaded) {
            let new_time = Instant::now();
            let dt = FloatDuration::from_std(new_time.duration_since(self.time));
            if dt.as_millis() > 0.0 {
                self.time = new_time;
                self.next_frame_time = self.player.get().map(|mut player| {
                    player.tick(dt);
                    new_time + player.time_til_next_frame()
                });
            }
        }

        self.render_movie_if_needed();
    }

    /// РћР±СЂР°Р±РѕС‚РєР° РѕРґРЅРѕРіРѕ СЃРѕР±С‹С‚РёСЏ РіРµР№РјРїР°РґР°: РІС‹Р±РѕСЂ Р°РєС‚РёРІРЅРѕРіРѕ РіРµР№РјРїР°РґР° Рё РґРµР№СЃС‚РІРёСЏ.
    fn handle_gamepad_event(&mut self, gilrs: &Gilrs, event: Event) {
        let id = event.id;
        if matches!(event.event, EventType::Disconnected) {
            if self.active_gamepad == Some(id) {
                self.active_gamepad = None;
                self.preferences
                    .set_joystick_status("РѕС‚РєР»СЋС‡С‘РЅ вЂ” РЅР°Р¶РјРёС‚Рµ РєРЅРѕРїРєСѓ РЅР° РіРµР№РјРїР°РґРµ".to_string());
                tracing::info!("РђРєС‚РёРІРЅС‹Р№ РіРµР№РјРїР°Рґ РѕС‚РєР»СЋС‡С‘РЅ");
            }
            return;
        }

        // РђРєС‚РёРІРЅРѕСЃС‚СЊ вЂ” РЅР°Р¶Р°С‚РёРµ РєРЅРѕРїРєРё РёР»Рё Р·Р°РјРµС‚РЅРѕРµ РѕС‚РєР»РѕРЅРµРЅРёРµ РѕСЃРё.
        let is_activity = match event.event {
            EventType::ButtonPressed(..) => true,
            EventType::AxisChanged(_, value, _) => value.abs() > 0.4,
            _ => false,
        };
        if is_activity {
            // Активным становится первый геймпад, на котором появилась активность.
            // Если прежний активный геймпад отключился (а событие Disconnected
            // могли и не получить — например, при переподключении устройства),
            // переключаемся на тот, где активность есть сейчас.
            let need_switch = match self.active_gamepad {
                None => true,
                Some(active) if active == id => false,
                Some(active) => gilrs.connected_gamepad(active).is_none(),
            };
            if need_switch {
                let name = gilrs
                    .connected_gamepad(id)
                    .map(|pad| pad.name().to_string())
                    .unwrap_or_else(|| "геймпад".to_string());
                let connected = gilrs.gamepads().count();
                tracing::info!("Активный геймпад: {name} (всего подключено: {connected})");
                self.active_gamepad = Some(id);
                self.preferences.set_joystick_status(format!(
                    "{name} (активный, подключено: {connected})"
                ));
            }
        }
        if self.active_gamepad != Some(id) {
            return;
        }
        if !self.preferences.launcher_settings().joystick_enabled {
            return;
        }
        match event.event {
            EventType::ButtonPressed(button, _) => self.on_gamepad_button(button, true),
            EventType::ButtonReleased(button, _) => self.on_gamepad_button(button, false),
            _ => {}
        }
    }

    /// РљРЅРѕРїРєР° РіРµР№РјРїР°РґР°: РІ РєР°С‚Р°Р»РѕРіРµ вЂ” РЅР°РІРёРіР°С†РёСЏ/Р·Р°РїСѓСЃРє, РІ РёРіСЂРµ вЂ” РјС‹С€СЊ Рё РєР»Р°РІРёС€Рё.
    /// Р Р°СЃРєР»Р°РґРєР° (РєР°РєР°СЏ РєРЅРѕРїРєР° вЂ” РєР°РєРѕРµ РґРµР№СЃС‚РІРёРµ) Р±РµСЂС‘С‚СЃСЏ РёР· settings.ini.
    fn on_gamepad_button(&mut self, button: gilrs::Button, pressed: bool) {
        use crate::launcher::PadAction;
        let Some(pad_button) = gilrs_button_to_pad_button(button) else {
            return;
        };
        let settings = self.preferences.launcher_settings();
        let Some(action) = settings.action_for(pad_button) else {
            return;
        };
        let in_game = self.player.get().is_some();
        if !in_game {
            if pressed {
                match action {
                    PadAction::ArrowLeft => {
                        self.gui.catalog_nav(-1, 0);
                        self.center_cursor_on_tile = true;
                    }
                    PadAction::ArrowRight => {
                        self.gui.catalog_nav(1, 0);
                        self.center_cursor_on_tile = true;
                    }
                    PadAction::ArrowUp => {
                        self.gui.catalog_nav(0, -1);
                        self.center_cursor_on_tile = true;
                    }
                    PadAction::ArrowDown => {
                        self.gui.catalog_nav(0, 1);
                        self.center_cursor_on_tile = true;
                    }
                    PadAction::Click | PadAction::Start | PadAction::Select => {
                        // Клик мышью в позиции курсора: плитка под курсором —
                        // запуск игры, иначе клик по кнопкам интерфейса.
                        self.gui.catalog_click(self.mouse_pos);
                    }
                    _ => {}
                }
            }
            return;
        }

        match action {
            PadAction::Click => {
                // РљР»РёРє вЂ” Р»РµРІР°СЏ РєРЅРѕРїРєР° РјС‹С€Рё РІ С‚РµРєСѓС‰РµР№ РїРѕР·РёС†РёРё РІРёСЂС‚СѓР°Р»СЊРЅРѕРіРѕ РєСѓСЂСЃРѕСЂР°.
                if pressed {
                    // Курсор над интерфейсом (кнопки горячей зоны, меню, диалоги)?
                    // Тогда это клик мышью по интерфейсу, а не по ролику.
                    self.gamepad_click_consumed = self.gui.wants_pointer_input();
                    if self.gamepad_click_consumed {
                        self.gui.click_at(self.mouse_pos);
                        return;
                    }
                } else if self.gamepad_click_consumed {
                    self.gamepad_click_consumed = false;
                    return;
                }
                let (x, y) = self.gui.window_to_movie_position(self.mouse_pos);
                let mouse_button = ruffle_core::events::MouseButton::Left;
                if pressed {
                    self.handle_player_event(PlayerEvent::MouseDown {
                        x,
                        y,
                        button: mouse_button,
                        index: None,
                    });
                } else {
                    self.handle_player_event(PlayerEvent::MouseUp {
                        x,
                        y,
                        button: mouse_button,
                    });
                }
            }
            PadAction::Back => {
                // Назад в каталог — только отдельное действие «Назад в каталог»
                // из настроек джойстика, без дублирования на Start/Select.
                if pressed {
                    let _ = self.event_loop_proxy.send_event(RuffleEvent::CloseFile);
                }
            }
            other => {
                if let Some(key) = action_key(other) {
                    let key = gamepad_key_descriptor(key);
                    if pressed {
                        self.handle_player_event(PlayerEvent::KeyDown { key });
                    } else {
                        self.handle_player_event(PlayerEvent::KeyUp { key });
                    }
                }
            }
        }
    }

    /// Р›РµРІС‹Р№ СЃС‚РёРє вЂ” РїРµСЂРµРјРµС‰РµРЅРёРµ РІРёСЂС‚СѓР°Р»СЊРЅРѕРіРѕ РєСѓСЂСЃРѕСЂР° РјС‹С€Рё РІ РёРіСЂРµ.
    fn update_gamepad_stick(&mut self, gilrs: &Gilrs) {
        let Some(id) = self.active_gamepad else {
            return;
        };
        let settings = self.preferences.launcher_settings();
        if !settings.joystick_enabled {
            return;
        }
        // РљСѓСЂСЃРѕСЂ РґРІРёРіР°РµРј С‚РѕР»СЊРєРѕ РІРѕ РІСЂРµРјСЏ РёРіСЂС‹.
        let Some(pad) = gilrs.connected_gamepad(id) else {
            return;
        };
        let x = pad.value(gilrs::Axis::LeftStickX);
        let y = pad.value(gilrs::Axis::LeftStickY);
        // Р’ XInput/WGI РїРѕР»РѕР¶РёС‚РµР»СЊРЅРѕРµ Р·РЅР°С‡РµРЅРёРµ Y вЂ” РІРІРµСЂС…, Р° РЅР° СЌРєСЂР°РЅРµ Y СЂР°СЃС‚С‘С‚ РІРЅРёР·.
        let (dx, dy) = apply_stick_deadzone(x, -y, settings.joystick_deadzone);
        let now = Instant::now();
        let dt = now
            .duration_since(self.last_stick_tick)
            .as_secs_f32()
            .clamp(0.0, 0.1);
        self.last_stick_tick = now;
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        let size = self.gui.window().inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        // Р§СѓРІСЃС‚РІРёС‚РµР»СЊРЅРѕСЃС‚СЊ 1.0 вЂ” РїРѕР»РЅС‹Р№ СЌРєСЂР°РЅ РїРѕ С€РёСЂРёРЅРµ РїСЂРёРјРµСЂРЅРѕ Р·Р° 1.7 СЃ.
        let speed = size.width as f32 * 0.6 * settings.joystick_sensitivity;
        let nx = (self.mouse_pos.x as f32 + dx * speed * dt)
            .clamp(0.0, size.width.saturating_sub(1) as f32);
        let ny = (self.mouse_pos.y as f32 + dy * speed * dt)
            .clamp(0.0, size.height.saturating_sub(1) as f32);
        self.mouse_pos = PhysicalPosition::new(nx as f64, ny as f64);
        // Двигаем и настоящий курсор системы, чтобы его было видно на экране.
        let _ = self
            .gui
            .window()
            .set_cursor_position(PhysicalPosition::new(nx, ny));
        self.mouse_move_pending = true;
        self.flush_mouse_move();
        self.gui.window().request_redraw();
    }

    fn handle_player_event(&mut self, event: PlayerEvent) -> bool {
        // Apply any pending mouse moves, so that the movie sees the latest
        // position before e.g. a click.
        self.flush_mouse_move();
        let handled = self.player.handle_event(event);

        // Handling an event may have made the movie need rendering (on demand).
        self.render_movie_if_needed();
        handled
    }

    fn flush_mouse_move(&mut self) {
        if !std::mem::take(&mut self.mouse_move_pending) {
            return;
        }

        let (x, y) = self.gui.window_to_movie_position(self.mouse_pos);
        self.player.handle_event(PlayerEvent::MouseMove { x, y });
        self.render_movie_if_needed();
    }

    fn render_movie_if_needed(&self) {
        let mut player = self.player.get();
        let player_needs_render = player.as_ref().is_some_and(|p| p.needs_render());
        if player_needs_render
            && !self.minimized
            && !self.occluded
            && let Some(player) = player.as_deref_mut()
        {
            player.render();
        }
        if player_needs_render || self.gui.needs_render() {
            self.gui.window().request_redraw();
        }
    }
}

pub struct App {
    main_window: Option<MainWindow>,
    runtime: Option<tokio::runtime::Runtime>,
    gilrs: Option<Gilrs>,
    event_loop_proxy: EventLoopProxy<RuffleEvent>,
    preferences: GlobalPreferences,
    font_database: fontdb::Database,
}

/// Enters the tokio runtime context.
/// This cannot be a method, as the borrow-checker would complain.
macro_rules! enter_runtime {
    ($this:expr) => {
        let _guard = $this.runtime.as_ref().map(|runtime| runtime.enter());
    };
}

impl App {
    pub fn new(preferences: GlobalPreferences) -> Result<(Self, EventLoop<RuffleEvent>), Error> {
        let event_loop = EventLoop::with_user_event().build()?;

        let mut font_database = fontdb::Database::default();
        font_database.load_system_fonts();

        let gilrs = Gilrs::new()
            .inspect_err(|err| {
                tracing::warn!("Gamepad support could not be initialized: {err}");
            })
            .ok();
        let event_loop_proxy = event_loop.create_proxy();
        let runtime = tokio::runtime::Runtime::new()?;

        Ok((
            Self {
                main_window: None,
                runtime: Some(runtime),
                gilrs,
                event_loop_proxy,
                font_database,
                preferences,
            },
            event_loop,
        ))
    }
}

impl ApplicationHandler<RuffleEvent> for App {
    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        enter_runtime!(self);

        if cause == StartCause::Init {
            let movie_url = self.preferences.cli.movie_url.clone();
            let icon_bytes = include_bytes!("../assets/favicon-32.rgba");
            let icon =
                Icon::from_rgba(icon_bytes.to_vec(), 32, 32).expect("App icon should be correct");

            let no_gui = self.preferences.cli.no_gui;
            let min_window_size = if no_gui {
                (16, 16)
            } else {
                (350, MENU_HEIGHT + 16)
            }
            .into();
            let preferred_width = self.preferences.cli.width;
            let preferred_height = self.preferences.cli.height;
            let start_fullscreen =
                self.preferences.cli.fullscreen || self.preferences.launcher_fullscreen();

            #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
            let mut window_attributes = WindowAttributes::default()
                .with_visible(false)
                .with_title("Ruffle")
                .with_window_icon(Some(icon))
                .with_min_inner_size(min_window_size);

            // РћРєРЅРѕ РєР°С‚Р°Р»РѕРіР° (Р±РµР· SWF РІ РєРѕРјР°РЅРґРЅРѕР№ СЃС‚СЂРѕРєРµ) вЂ” СЂР°Р·СѓРјРЅРѕРіРѕ СЂР°Р·РјРµСЂР°.
            if movie_url.is_none() {
                window_attributes =
                    window_attributes.with_inner_size(LogicalSize::new(980.0, 510.0));
            }

            #[cfg(target_os = "linux")]
            {
                use winit::platform::startup_notify::{
                    self, EventLoopExtStartupNotify, WindowAttributesExtStartupNotify,
                };
                use winit::platform::wayland::WindowAttributesExtWayland;
                window_attributes = window_attributes.with_name("rs.ruffle.Ruffle", "main");
                if let Some(token) = event_loop.read_token_from_env() {
                    startup_notify::reset_activation_token_env();
                    window_attributes = window_attributes.with_activation_token(token);
                }
            }

            let event_loop_proxy = self.event_loop_proxy.clone();
            let preferences = self.preferences.clone();
            let window = event_loop
                .create_window(window_attributes)
                .expect("Window should be created");
            let max_window_size = get_screen_size(&window);
            window.set_max_inner_size(Some(max_window_size));
            let window = Arc::new(window);
            let font_database = self.font_database.clone();

            let mut gui = GuiController::new(
                window.clone(),
                event_loop_proxy.clone(),
                preferences.clone(),
                &font_database,
                movie_url.clone(),
                no_gui,
            )
            .expect("GUI controller should be created");

            let mut player = PlayerController::new(
                event_loop_proxy.clone(),
                window.clone(),
                gui.descriptors().clone(),
                font_database,
                preferences.clone(),
                gui.file_picker(),
            );

            if let Some(movie_url) = &movie_url {
                gui.create_movie(
                    &mut player,
                    LaunchOptions::from(&preferences),
                    ContentDescriptor {
                        url: movie_url.clone(),
                        root_content_path: None,
                    },
                );
            }
            // Р•СЃР»Рё SWF РЅРµ РїРµСЂРµРґР°РЅ РІ РєРѕРјР°РЅРґРЅРѕР№ СЃС‚СЂРѕРєРµ, РїРѕРєР°Р·С‹РІР°РµРј РєР°С‚Р°Р»РѕРі РёРіСЂ
            // (СЌРєСЂР°РЅ РєР°С‚Р°Р»РѕРіР° СЂРёСЃСѓРµС‚СЃСЏ, РїРѕРєР° РёРіСЂРѕРє РЅРµ Р·Р°РїСѓС‰РµРЅ) вЂ” Р±РµР· РґРёР°Р»РѕРіР° РѕС‚РєСЂС‹С‚РёСЏ С„Р°Р№Р»Р°.

            let mut loaded = LoadingState::Loading;

            if movie_url.is_none() {
                // РЎСЂР°Р·Сѓ РїРѕРєР°Р·С‹РІР°РµРј РѕРєРЅРѕ РєР°С‚Р°Р»РѕРіР° РІ РЅСѓР¶РЅРѕРј СЂРµР¶РёРјРµ РѕРєРЅР°.
                window.set_fullscreen(if start_fullscreen {
                    Some(Fullscreen::Borderless(None))
                } else {
                    None
                });
                window.set_visible(true);
                loaded = LoadingState::Loaded;
            }

            self.main_window = Some(MainWindow {
                preferences,
                gui,
                player,
                min_window_size,
                max_window_size,
                no_gui,
                preferred_width,
                preferred_height,
                start_fullscreen,
                loaded,
                minimized: false,
                occluded: false,
                mouse_pos: PhysicalPosition::new(0.0, 0.0),
                mouse_move_pending: false,
                hotspot: false,
                pending_show: movie_url.is_none(),
                active_gamepad: None,
                last_stick_tick: Instant::now(),
                center_cursor_on_tile: false,
                gamepad_click_consumed: false,
                modifiers: Modifiers::default(),
                time: Instant::now(),
                next_frame_time: None,
                event_loop_proxy,
            });
        }
    }

    fn resumed(&mut self, _event_loop: &ActiveEventLoop) {}

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: RuffleEvent) {
        enter_runtime!(self);

        match (&mut self.main_window, event) {
            (Some(main_window), RuffleEvent::TaskPoll(task)) => main_window.player.poll(task),

            (Some(main_window), RuffleEvent::OnMetadata(swf_header)) => {
                main_window.on_metadata(swf_header)
            }

            (Some(main_window), RuffleEvent::ContextMenuItemClicked(index)) => {
                if let Some(mut player) = main_window.player.get() {
                    player.run_context_menu_callback(index);
                }
            }

            (Some(main_window), RuffleEvent::BrowseAndOpen(options, open_type)) => {
                let event_loop = main_window.event_loop_proxy.clone();
                let picker = main_window.gui.file_picker();
                tokio::spawn(async move {
                    let picked = match open_type {
                        OpenType::File => {
                            picker.pick_ruffle_file(None).await.map(|file| (file, None))
                        }
                        OpenType::Directory => picker
                            .pick_ruffle_directory_and_content(None)
                            .await
                            .map(|(dir, file)| (file, Some(dir))),
                    };

                    if let Some(desc) =
                        picked.and_then(|(file, dir)| ContentDescriptor::new_local(&file, dir))
                    {
                        let _ = event_loop.send_event(RuffleEvent::Open(desc, options));
                    }
                });
            }

            (Some(main_window), RuffleEvent::Open(desc, options)) => {
                main_window
                    .gui
                    .create_movie(&mut main_window.player, *options, desc);
            }

            (Some(main_window), RuffleEvent::OpenDialog(descriptor)) => {
                main_window.gui.open_dialog(descriptor);
            }

            (Some(main_window), RuffleEvent::CloseFile) => {
                main_window.gui.window().set_title("Ruffle"); // Reset title since file has been closed.
                main_window.gui.close_movie(&mut main_window.player);
            }

            (Some(main_window), RuffleEvent::ExportBundle) => {
                main_window.gui.export_bundle();
            }

            (Some(main_window), RuffleEvent::EnterFullScreen) => {
                if let Some(mut player) = main_window.player.get()
                    && player.is_playing()
                {
                    player.set_fullscreen(true);
                }
            }

            (Some(main_window), RuffleEvent::ExitFullScreen) => {
                if let Some(mut player) = main_window.player.get()
                    && player.is_playing()
                {
                    player.set_fullscreen(false);
                }
            }

            (Some(main_window), RuffleEvent::PlayerNotification(notification)) => {
                match notification {
                    PlayerNotification::ImeNotification(ImeNotification::ImeReady {
                        purpose,
                        cursor_area,
                    }) => {
                        let ime_enabled = main_window.preferences.ime_enabled().unwrap_or(false);
                        main_window.gui.set_ime_allowed(ime_enabled);
                        main_window.gui.set_ime_purpose(purpose);
                        main_window.gui.set_ime_cursor_area(cursor_area);
                    }
                    PlayerNotification::ImeNotification(ImeNotification::ImePurposeUpdated(
                        purpose,
                    )) => {
                        main_window.gui.set_ime_purpose(purpose);
                    }
                    PlayerNotification::ImeNotification(ImeNotification::ImeCursorAreaUpdated(
                        cursor_area,
                    )) => {
                        main_window.gui.set_ime_cursor_area(cursor_area);
                    }
                    PlayerNotification::ImeNotification(ImeNotification::ImeNotReady) => {
                        main_window.gui.set_ime_allowed(false);
                    }
                }
            }

            (_, RuffleEvent::ExitRequested) => {
                event_loop.exit();
            }

            _ => {}
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        enter_runtime!(self);

        if let Some(main_window) = &mut self.main_window {
            main_window.window_event(event_loop, event);
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        enter_runtime!(self);

        if let Some(main_window) = &mut self.main_window {
            main_window.about_to_wait(self.gilrs.as_mut());

            // The event loop is finished; let's find out how long we need to wait for.
            // We don't need to worry about earlier update requests, as it's the
            // only place where we're setting control flow, and events cancel wait.
            // Note: the control flow might be set to `ControlFlow::WaitUntil` with a
            // timestamp in the past! Take that into consideration when changing this code.
            if let Some(next_frame_time) = main_window.next_frame_time {
                event_loop.set_control_flow(ControlFlow::WaitUntil(next_frame_time));
            } else if self.gilrs.is_some() {
                // Ролик не запущен (каталог/меню) — тиков игрока нет, поэтому сами
                // будим цикл событий, чтобы регулярно опрашивать геймпад.
                event_loop.set_control_flow(ControlFlow::WaitUntil(
                    Instant::now() + std::time::Duration::from_millis(30),
                ));
            }
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        // `MainWindow` needs a tokio context to properly drop.
        {
            enter_runtime!(self);
            let _ = self.main_window.take();
        }

        // Manually stop the tokio runtime: this makes sure that any pending Player-bound futures
        // are properly cancelled and put back on the winit event loop before it closes, preventing
        // them from being dropped on the wrong thread and causing a panic.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_timeout(std::time::Duration::from_secs(1));
        }
    }
}

enum LoadingState {
    Loading,
    WaitingForResize,
    Loaded,
}

/// РљР»Р°РІРёС€Рё, РІ РєРѕС‚РѕСЂС‹Рµ РїСЂРµРІСЂР°С‰Р°СЋС‚СЃСЏ РєРЅРѕРїРєРё РіРµР№РјРїР°РґР°.
#[derive(Clone, Copy)]
enum GamepadKey {
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Enter,
    Space,
}

fn gilrs_button_to_pad_button(button: gilrs::Button) -> Option<crate::launcher::PadButton> {
    use crate::launcher::PadButton as P;
    use gilrs::Button;
    match button {
        Button::South => Some(P::South),
        Button::East => Some(P::East),
        Button::North => Some(P::North),
        Button::West => Some(P::West),
        Button::LeftTrigger => Some(P::LeftTrigger),
        Button::RightTrigger => Some(P::RightTrigger),
        Button::LeftTrigger2 => Some(P::LeftTrigger2),
        Button::RightTrigger2 => Some(P::RightTrigger2),
        Button::Select => Some(P::Select),
        Button::Start => Some(P::Start),
        Button::DPadUp => Some(P::DPadUp),
        Button::DPadDown => Some(P::DPadDown),
        Button::DPadLeft => Some(P::DPadLeft),
        Button::DPadRight => Some(P::DPadRight),
        _ => None,
    }
}

fn action_key(action: crate::launcher::PadAction) -> Option<GamepadKey> {
    use crate::launcher::PadAction as A;
    match action {
        A::ArrowLeft => Some(GamepadKey::ArrowLeft),
        A::ArrowRight => Some(GamepadKey::ArrowRight),
        A::ArrowUp => Some(GamepadKey::ArrowUp),
        A::ArrowDown => Some(GamepadKey::ArrowDown),
        A::Enter => Some(GamepadKey::Enter),
        A::Space => Some(GamepadKey::Space),
        _ => None,
    }
}

fn gamepad_key_descriptor(key: GamepadKey) -> ruffle_core::events::KeyDescriptor {
    use ruffle_core::events::{
        KeyDescriptor, KeyLocation, LogicalKey, NamedKey as RuffleNamedKey, PhysicalKey,
    };
    let (physical_key, logical_key) = match key {
        GamepadKey::ArrowLeft => (
            PhysicalKey::ArrowLeft,
            LogicalKey::Named(RuffleNamedKey::ArrowLeft),
        ),
        GamepadKey::ArrowRight => (
            PhysicalKey::ArrowRight,
            LogicalKey::Named(RuffleNamedKey::ArrowRight),
        ),
        GamepadKey::ArrowUp => (
            PhysicalKey::ArrowUp,
            LogicalKey::Named(RuffleNamedKey::ArrowUp),
        ),
        GamepadKey::ArrowDown => (
            PhysicalKey::ArrowDown,
            LogicalKey::Named(RuffleNamedKey::ArrowDown),
        ),
        GamepadKey::Enter => (PhysicalKey::Enter, LogicalKey::Named(RuffleNamedKey::Enter)),
        // РџСЂРѕР±РµР» Ruffle РѕС‚РѕР±СЂР°Р¶Р°РµС‚ РІ СЃРёРјРІРѕР» ' ', Р° РЅРµ РІ NamedKey.
        GamepadKey::Space => (PhysicalKey::Space, LogicalKey::Character(' ')),
    };
    KeyDescriptor {
        physical_key,
        logical_key,
        key_location: KeyLocation::Standard,
    }
}

/// РњС‘СЂС‚РІР°СЏ Р·РѕРЅР° СЃ В«РІС‹С‚СЏРіРёРІР°РЅРёРµРјВ» РѕСЃС‚Р°РІС€РµРіРѕСЃСЏ РґРёР°РїР°Р·РѕРЅР° РґРѕ 0..1.
fn apply_stick_deadzone(x: f32, y: f32, deadzone: f32) -> (f32, f32) {
    let magnitude = (x * x + y * y).sqrt();
    if magnitude <= deadzone || magnitude <= f32::EPSILON {
        return (0.0, 0.0);
    }
    let scaled = ((magnitude - deadzone) / (1.0 - deadzone)).min(1.0);
    let k = scaled / magnitude;
    (x * k, y * k)
}
