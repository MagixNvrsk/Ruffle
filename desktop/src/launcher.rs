//! Кастомный лаунчер («приложение-плеер») для учебных Flash-игр.
//!
//! Сканирует подпапки рядом с исполняемым файлом, строит каталог плиток
//! (3×2 на экран, название — имя папки, картинка — `logo.jpg` из папки)
//! и хранит настройки в `settings.ini` рядом с exe.

use crate::custom_event::RuffleEvent;
use crate::player::LaunchOptions;
use crate::preferences::GlobalPreferences;
use clap::ValueEnum;
use egui::{
    Align, Align2, Color32, ColorImage, Context, FontId, Id, Order, Pos2, Rect, RichText, Stroke,
    TextureHandle, TextureOptions, Ui, Vec2,
};
use ruffle_core::StageScaleMode;
use ruffle_frontend_utils::content::ContentDescriptor;
use ruffle_render::quality::StageQuality;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use winit::event_loop::EventLoopProxy;

pub const SETTINGS_FILE_NAME: &str = "settings.ini";

/// Плиток на экране: 3 по ширине, 2 по высоте.
pub const GRID_COLS: usize = 3;
pub const GRID_ROWS: usize = 2;
pub const PAGE_SIZE: usize = GRID_COLS * GRID_ROWS;

/// Папка, в которой лежит исполняемый файл плеера.
pub fn app_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn settings_path() -> PathBuf {
    app_dir().join(SETTINGS_FILE_NAME)
}

/// Кнопка геймпада (Xbox-совместимая раскладка), доступная для переназначения.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum PadButton {
    South,
    East,
    North,
    West,
    LeftTrigger,
    RightTrigger,
    LeftTrigger2,
    RightTrigger2,
    Select,
    Start,
    DPadUp,
    DPadDown,
    DPadLeft,
    DPadRight,
}

impl PadButton {
    pub const ALL: [PadButton; 14] = [
        PadButton::South,
        PadButton::East,
        PadButton::North,
        PadButton::West,
        PadButton::LeftTrigger2,
        PadButton::RightTrigger2,
        PadButton::LeftTrigger,
        PadButton::RightTrigger,
        PadButton::Select,
        PadButton::Start,
        PadButton::DPadUp,
        PadButton::DPadDown,
        PadButton::DPadLeft,
        PadButton::DPadRight,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PadButton::South => "A",
            PadButton::East => "B",
            PadButton::North => "Y",
            PadButton::West => "X",
            PadButton::LeftTrigger => "LT",
            PadButton::RightTrigger => "RT",
            PadButton::LeftTrigger2 => "LB",
            PadButton::RightTrigger2 => "RB",
            PadButton::Select => "Back",
            PadButton::Start => "Start",
            PadButton::DPadUp => "D-Pad вверх",
            PadButton::DPadDown => "D-Pad вниз",
            PadButton::DPadLeft => "D-Pad влево",
            PadButton::DPadRight => "D-Pad вправо",
        }
    }

    /// Имя для settings.ini.
    pub fn key(self) -> &'static str {
        match self {
            PadButton::South => "south",
            PadButton::East => "east",
            PadButton::North => "north",
            PadButton::West => "west",
            PadButton::LeftTrigger => "lt",
            PadButton::RightTrigger => "rt",
            PadButton::LeftTrigger2 => "lb",
            PadButton::RightTrigger2 => "rb",
            PadButton::Select => "select",
            PadButton::Start => "start",
            PadButton::DPadUp => "dpad_up",
            PadButton::DPadDown => "dpad_down",
            PadButton::DPadLeft => "dpad_left",
            PadButton::DPadRight => "dpad_right",
        }
    }

    pub fn from_key(value: &str) -> Option<Self> {
        let value = value.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|b| b.key() == value)
    }
}

/// Действие, на которое назначается кнопка геймпада.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum PadAction {
    Click,
    Back,
    Start,
    Select,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Enter,
    Space,
}

impl PadAction {
    pub const ALL: [PadAction; 10] = [
        PadAction::Click,
        PadAction::Back,
        PadAction::Start,
        PadAction::Select,
        PadAction::ArrowLeft,
        PadAction::ArrowRight,
        PadAction::ArrowUp,
        PadAction::ArrowDown,
        PadAction::Enter,
        PadAction::Space,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PadAction::Click => "Клик мышью (в каталоге — запуск игры)",
            PadAction::Back => "Назад в каталог",
            PadAction::Start => "Start: в каталоге — запуск, в игре — в каталог",
            PadAction::Select => "Back/Select: в каталоге — запуск, в игре — в каталог",
            PadAction::ArrowLeft => "Стрелка влево / выбор в каталоге",
            PadAction::ArrowRight => "Стрелка вправо / выбор в каталоге",
            PadAction::ArrowUp => "Стрелка вверх / выбор в каталоге",
            PadAction::ArrowDown => "Стрелка вниз / выбор в каталоге",
            PadAction::Enter => "Клавиша Enter",
            PadAction::Space => "Клавиша Пробел",
        }
    }

    /// Имя для settings.ini (ключ `map_<имя>`).
    pub fn key(self) -> &'static str {
        match self {
            PadAction::Click => "click",
            PadAction::Back => "back",
            PadAction::Start => "start",
            PadAction::Select => "select",
            PadAction::ArrowLeft => "arrow_left",
            PadAction::ArrowRight => "arrow_right",
            PadAction::ArrowUp => "arrow_up",
            PadAction::ArrowDown => "arrow_down",
            PadAction::Enter => "enter",
            PadAction::Space => "space",
        }
    }

    pub fn from_key(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.key() == value)
    }
}

/// Раскладка по умолчанию под Xbox-совместимый геймпад.
pub fn default_button_mapping() -> HashMap<PadAction, PadButton> {
    use PadAction as A;
    use PadButton as B;
    HashMap::from([
        (A::Click, B::South),
        (A::Back, B::East),
        (A::Start, B::Start),
        (A::Select, B::Select),
        (A::ArrowLeft, B::DPadLeft),
        (A::ArrowRight, B::DPadRight),
        (A::ArrowUp, B::DPadUp),
        (A::ArrowDown, B::DPadDown),
        (A::Enter, B::West),
        (A::Space, B::North),
    ])
}

/// Настройки плеера, сохраняемые в `settings.ini`.
#[derive(Clone, Debug)]
pub struct LauncherSettings {
    pub fullscreen: bool,
    pub joystick_enabled: bool,
    pub joystick_deadzone: f32,
    pub joystick_sensitivity: f32,
    /// Качество рендеринга (меню «Вид → Качество»).
    pub quality: Option<StageQuality>,
    /// Режим масштабирования (меню «Вид → Режим масштабирования»).
    pub scale: Option<StageScaleMode>,
    /// Принудительный режим масштабирования («Вид → Принудительно»).
    pub force_scale: bool,
    /// Переназначение действий на кнопки геймпада.
    pub buttons: HashMap<PadAction, PadButton>,
}

impl Default for LauncherSettings {
    fn default() -> Self {
        Self {
            fullscreen: false,
            joystick_enabled: true,
            joystick_deadzone: 0.25,
            joystick_sensitivity: 1.0,
            quality: None,
            scale: None,
            force_scale: false,
            buttons: default_button_mapping(),
        }
    }
}

fn enum_name<T: ValueEnum>(value: T) -> String {
    value
        .to_possible_value()
        .map(|v| v.get_name().to_string())
        .unwrap_or_default()
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" | "да" => Some(true),
        "0" | "false" | "no" | "off" | "нет" => Some(false),
        _ => None,
    }
}

impl LauncherSettings {
    /// Читает `settings.ini` рядом с exe. `None`, если файла нет или он не прочитан.
    pub fn load() -> Option<Self> {
        let path = settings_path();
        let text = fs::read_to_string(&path).ok()?;
        // Файл есть — значит следующий запуск полноэкранный (если в файле не написано иное).
        let mut settings = Self {
            fullscreen: true,
            ..Self::default()
        };
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty()
                || line.starts_with('#')
                || line.starts_with(';')
                || line.starts_with('[')
            {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim().to_ascii_lowercase();
            let value = value.trim();
            match key.as_str() {
                "fullscreen" => {
                    if let Some(v) = parse_bool(value) {
                        settings.fullscreen = v;
                    }
                }
                "joystick_enabled" | "joystick" => {
                    if let Some(v) = parse_bool(value) {
                        settings.joystick_enabled = v;
                    }
                }
                "joystick_deadzone" | "deadzone" => {
                    if let Ok(v) = value.parse::<f32>() {
                        settings.joystick_deadzone = v.clamp(0.0, 0.9);
                    }
                }
                "joystick_sensitivity" | "sensitivity" => {
                    if let Ok(v) = value.parse::<f32>() {
                        settings.joystick_sensitivity = v.clamp(0.1, 5.0);
                    }
                }
                "quality" => {
                    if let Ok(v) = StageQuality::from_str(value, true) {
                        settings.quality = Some(v);
                    }
                }
                "scale" | "scale_mode" => {
                    if let Ok(v) = StageScaleMode::from_str(value, true) {
                        settings.scale = Some(v);
                    }
                }
                "force_scale" => {
                    if let Some(v) = parse_bool(value) {
                        settings.force_scale = v;
                    }
                }
                _ => {
                    if let Some(action_key) = key.strip_prefix("map_")
                        && let Some(action) = PadAction::from_key(action_key)
                        && let Some(button) = PadButton::from_key(value)
                    {
                        settings.buttons.insert(action, button);
                    }
                }
            }
        }
        Some(settings)
    }

    /// Записывает `settings.ini` рядом с exe.
    pub fn save(&self) -> std::io::Result<PathBuf> {
        let path = settings_path();
        let mut text = format!(
            "# Настройки плеера. Создано пунктом меню «Файл → Сохранить настройки».\n\
             # Пока этот файл лежит рядом с программой, плеер запускается на весь экран\n\
             # с каталогом игр и сохранёнными настройками.\n\
             \n\
             [player]\n\
             fullscreen={}\n\
             \n\
             [joystick]\n\
             joystick_enabled={}\n\
             joystick_deadzone={:.2}\n\
             joystick_sensitivity={:.2}\n",
            u8::from(self.fullscreen),
            u8::from(self.joystick_enabled),
            self.joystick_deadzone,
            self.joystick_sensitivity,
        );
        if let Some(quality) = self.quality {
            text.push_str(&format!("quality={}\n", enum_name(quality)));
        }
        if let Some(scale) = self.scale {
            text.push_str(&format!("scale={}\n", enum_name(scale)));
        }
        text.push_str(&format!("force_scale={}\n", u8::from(self.force_scale)));
        text.push_str("\n[joystick_buttons]\n");
        for action in PadAction::ALL {
            let button = self
                .buttons
                .get(&action)
                .copied()
                .unwrap_or_else(|| default_button_mapping()[&action]);
            text.push_str(&format!("map_{}={}\n", action.key(), button.key()));
        }
        fs::write(&path, text)?;
        Ok(path)
    }

    /// Обратный поиск: какое действие назначено на эту кнопку.
    pub fn action_for(&self, button: PadButton) -> Option<PadAction> {
        PadAction::ALL
            .into_iter()
            .find(|action| self.buttons.get(action) == Some(&button))
    }
}

/// Найденная в каталоге игра.
#[derive(Clone, Debug)]
pub struct CatalogEntry {
    pub name: String,
    pub swf: PathBuf,
    pub logo: Option<PathBuf>,
}

/// Сканирует подпапки `root` и находит там `game.swf` (регистр букв не важен,
/// можно на любой глубине внутри папки). Плитка получает имя папки и `logo.jpg`
/// из этой папки.
pub fn scan_catalog(root: &Path) -> Vec<CatalogEntry> {
    let mut dirs: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(read_dir) = fs::read_dir(root) {
        for entry in read_dir.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            dirs.push((name, path));
        }
    }
    dirs.sort_by(|a, b| {
        a.0.to_lowercase()
            .cmp(&b.0.to_lowercase())
            .then_with(|| a.0.cmp(&b.0))
    });

    let mut result = Vec::new();
    for (name, dir) in dirs {
        let Some(swf) = find_game_swf(&dir) else {
            continue;
        };
        let logo = find_logo(&dir).or_else(|| swf.parent().and_then(find_logo));
        result.push(CatalogEntry { name, swf, logo });
    }
    result
}

fn is_skipped_dir(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy();
    name.starts_with('.') || name.eq_ignore_ascii_case("node_modules")
}

fn find_game_swf(dir: &Path) -> Option<PathBuf> {
    let mut best: Option<(usize, PathBuf)> = None;
    for entry in walkdir::WalkDir::new(dir)
        .max_depth(6)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !is_skipped_dir(e.file_name()))
        .flatten()
    {
        if !entry.file_type().is_file() {
            continue;
        }
        if entry
            .file_name()
            .to_string_lossy()
            .eq_ignore_ascii_case("game.swf")
        {
            let depth = entry.depth();
            if best
                .as_ref()
                .is_none_or(|(best_depth, _)| depth < *best_depth)
            {
                best = Some((depth, entry.path().to_path_buf()));
            }
        }
    }
    best.map(|(_, path)| path)
}

fn find_logo(dir: &Path) -> Option<PathBuf> {
    let read_dir = fs::read_dir(dir).ok()?;
    for entry in read_dir.flatten() {
        if entry
            .file_name()
            .to_string_lossy()
            .eq_ignore_ascii_case("logo.jpg")
        {
            let path = entry.path();
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

enum LogoState {
    Unloaded,
    Ready(TextureHandle, Vec2),
    Failed,
}

/// Экран каталога, кнопка выхода и окно настроек джойстика.
pub struct LauncherUi {
    event_loop: EventLoopProxy<RuffleEvent>,
    preferences: GlobalPreferences,
    entries: Vec<CatalogEntry>,
    logos: Vec<LogoState>,
    selected: usize,
    /// Открыто ли окно настроек джойстика.
    pub show_joystick: bool,
    /// Показать меню программы (кнопка «Меню») до следующей загрузки игры.
    pub show_menu_override: bool,
    /// Время последнего запуска игры с геймпада (защита от повторного запуска).
    last_launch: Option<Instant>,
    /// Прямоугольники плиток последнего кадра каталога (координаты egui):
    /// по ним работает клик геймпадом и подвод курсора к выделенной плитке.
    tile_rects: Vec<(usize, Rect)>,
    toast: Option<(String, Instant)>,
}

impl LauncherUi {
    pub fn new(event_loop: EventLoopProxy<RuffleEvent>, preferences: GlobalPreferences) -> Self {
        let entries = scan_catalog(&app_dir());
        tracing::info!("Каталог игр: найдено игр — {}", entries.len());
        let logos = entries.iter().map(|_| LogoState::Unloaded).collect();
        Self {
            event_loop,
            preferences,
            entries,
            logos,
            selected: 0,
            show_joystick: false,
            show_menu_override: false,
            last_launch: None,
            tile_rects: Vec::new(),
            toast: None,
        }
    }

    /// Пересканировать каталог (вызывается при возврате из игры).
    pub fn rescan(&mut self) {
        self.entries = scan_catalog(&app_dir());
        self.logos = self.entries.iter().map(|_| LogoState::Unloaded).collect();
        if self.selected >= self.entries.len() {
            self.selected = 0;
        }
        tracing::info!("Каталог игр обновлён: найдено игр — {}", self.entries.len());
    }

    pub fn toast(&mut self, message: impl Into<String>) {
        self.toast = Some((message.into(), Instant::now()));
    }

    /// Перемещение выделения в каталоге (крестовина геймпада).
    /// Сетка всегда 3×2, поэтому шаг по строке — 3 плитки; при выходе за
    /// страницу выделение переходит на соседнюю страницу.
    pub fn nav(&mut self, dx: i32, dy: i32) {
        if self.entries.is_empty() {
            return;
        }
        let n = self.entries.len() as i32;
        let step = dx + dy * GRID_COLS as i32;
        let idx = (self.selected as i32 + step).clamp(0, n - 1) as usize;
        self.selected = idx;
    }

    /// Индекс выделенной плитки.
    pub fn selected_index(&self) -> usize {
        self.selected
    }

    /// Плитка каталога под точкой (координаты egui). Под окном настроек джойстика
    /// клики по плиткам не ловим — кликает само окно.
    pub fn tile_at(&self, point: Pos2) -> Option<usize> {
        if self.show_joystick {
            return None;
        }
        self.tile_rects
            .iter()
            .find(|(_, rect)| rect.contains(point))
            .map(|(index, _)| *index)
    }

    /// Центр плитки в координатах egui (подвести курсор после навигации крестовиной).
    pub fn tile_center(&self, index: usize) -> Option<Pos2> {
        self.tile_rects
            .iter()
            .find(|(i, _)| *i == index)
            .map(|(_, rect)| rect.center())
    }

    /// Запуск плитки по клику геймпадом (с защитой от повторного срабатывания).
    pub fn open_tile(&mut self, index: usize) -> bool {
        if index >= self.entries.len() {
            return false;
        }
        if self
            .last_launch
            .is_some_and(|t| t.elapsed() < Duration::from_millis(1200))
        {
            return true;
        }
        self.last_launch = Some(Instant::now());
        self.selected = index;
        self.launch(index);
        true
    }

    /// Клик геймпадом по точке (координаты egui): если под курсором плитка —
    /// запускаем игру. Возвращает true, если плитка была найдена.
    pub fn click_tile_at(&mut self, point: Pos2) -> bool {
        let Some(index) = self.tile_at(point) else {
            return false;
        };
        self.open_tile(index)
    }

    fn launch(&self, index: usize) {
        let Some(entry) = self.entries.get(index) else {
            return;
        };
        let Some(descriptor) = ContentDescriptor::new_local(&entry.swf, None) else {
            tracing::error!("Не удалось открыть {}", entry.swf.display());
            return;
        };
        tracing::info!("Запуск игры «{}»: {}", entry.name, entry.swf.display());
        let options = LaunchOptions::from(&self.preferences);
        let _ = self
            .event_loop
            .send_event(RuffleEvent::Open(descriptor, Box::new(options)));
    }

    fn ensure_logo(&mut self, ctx: &Context, index: usize) -> Option<(egui::TextureId, Vec2)> {
        let logo_path = self.entries.get(index)?.logo.clone();
        let state = self.logos.get_mut(index)?;
        if matches!(state, LogoState::Unloaded) {
            *state = match logo_path {
                None => LogoState::Failed,
                Some(path) => match image::open(&path) {
                    Ok(img) => {
                        let img = if img.width() > 700 || img.height() > 700 {
                            img.thumbnail(700, 700)
                        } else {
                            img
                        };
                        let rgba = img.to_rgba8();
                        let (w, h) = rgba.dimensions();
                        if w == 0 || h == 0 {
                            tracing::warn!("Пустое изображение {}", path.display());
                            LogoState::Failed
                        } else {
                            let color = ColorImage::from_rgba_unmultiplied(
                                [w as usize, h as usize],
                                rgba.as_raw(),
                            );
                            let handle =
                                ctx.load_texture(format!("logo-{index}"), color, TextureOptions::LINEAR);
                            tracing::info!("Загружен logo.jpg: {}", path.display());
                            LogoState::Ready(handle, Vec2::new(w as f32, h as f32))
                        }
                    }
                    Err(err) => {
                        tracing::warn!("Не удалось прочитать logo.jpg {}: {err}", path.display());
                        LogoState::Failed
                    }
                },
            };
        }
        match state {
            LogoState::Ready(handle, size) => Some((handle.id(), *size)),
            _ => None,
        }
    }

    fn page_count(&self) -> usize {
        self.entries.len().div_ceil(PAGE_SIZE).max(1)
    }

    fn page_prev(&mut self) {
        let page = self.selected / PAGE_SIZE;
        if page > 0 {
            self.selected = (page - 1) * PAGE_SIZE;
        }
    }

    fn page_next(&mut self) {
        let page = self.selected / PAGE_SIZE;
        if page + 1 < self.page_count() {
            self.selected = (page + 1) * PAGE_SIZE;
        }
    }

    /// Экран каталога: сетка 3×2 плитки, размер которых пересчитывается под
    /// текущий размер окна/экрана. Если игр больше 6 — страницы.
    pub fn show_catalog(&mut self, ctx: &Context, ui: &mut Ui) {
        self.tile_rects.clear();
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let bg = ui.max_rect();
            ui.painter()
                .rect_filled(bg, 0.0, Color32::from_rgb(16, 20, 28));

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                ui.label(
                    RichText::new("Выберите игру")
                        .size(24.0)
                        .strong()
                        .color(Color32::from_rgb(255, 214, 120)),
                );
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(16.0);
                    if self.page_count() > 1 {
                        let page = self.selected / PAGE_SIZE + 1;
                        let pages = self.page_count();
                        if ui
                            .button(RichText::new("Далее").size(16.0))
                            .clicked()
                        {
                            self.page_next();
                        }
                        ui.label(RichText::new(format!("{page} / {pages}")).size(18.0));
                        if ui
                            .button(RichText::new("Назад").size(16.0))
                            .clicked()
                        {
                            self.page_prev();
                        }
                    }
                });
            });
            ui.add_space(8.0);

            let n = self.entries.len();
            if n == 0 {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("Игры не найдены").size(22.0).strong());
                    ui.add_space(8.0);
                    ui.label(
                        "Положите рядом с программой папки с файлом game.swf \
                         (и, при желании, logo.jpg внутри папки).",
                    );
                });
                return;
            }

            // Вся оставшаяся площадь делится ровно на 3 столбца × 2 строки.
            let avail = ui.available_size();
            let gap = 14.0_f32;
            let margin = 14.0_f32;
            let tile_w = ((avail.x - margin * 2.0 - gap * (GRID_COLS as f32 - 1.0))
                / GRID_COLS as f32)
                .max(60.0);
            let tile_h = ((avail.y - gap * (GRID_ROWS as f32 - 1.0)) / GRID_ROWS as f32).max(60.0);

            let page = (self.selected / PAGE_SIZE).min(self.page_count() - 1);
            let first = page * PAGE_SIZE;

            let mut clicked: Option<usize> = None;
            ui.horizontal(|ui| {
                ui.add_space(margin);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(gap, gap);
                    for row in 0..GRID_ROWS {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(gap, gap);
                            for col in 0..GRID_COLS {
                                let index = first + row * GRID_COLS + col;
                                if index >= n {
                                    break;
                                }
                                if self.tile(ui, ctx, index, tile_w, tile_h) {
                                    clicked = Some(index);
                                }
                            }
                        });
                    }
                });
            });

            if let Some(index) = clicked {
                self.selected = index;
                self.launch(index);
            }
        });
    }

    fn tile(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        index: usize,
        tile_w: f32,
        tile_h: f32,
    ) -> bool {
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(tile_w, tile_h), egui::Sense::click());
        self.tile_rects.push((index, rect));
        let hovered = response.hovered();
        let selected = index == self.selected;
        let painter = ui.painter_at(rect);

        let fill = if selected {
            Color32::from_rgb(74, 58, 28)
        } else if hovered {
            Color32::from_rgb(46, 58, 82)
        } else {
            Color32::from_rgb(30, 36, 50)
        };
        painter.rect_filled(rect, 10.0, fill);

        let pad = 10.0_f32;
        let name_h = 34.0_f32;
        let img_h = (tile_h - name_h).max(20.0);
        if let Some((texture_id, native)) = self.ensure_logo(ctx, index) {
            let box_w = (tile_w - pad * 2.0).max(10.0);
            let box_h = (img_h - pad).max(10.0);
            let scale = (box_w / native.x).min(box_h / native.y).max(0.01);
            let drawn = native * scale;
            let center = Pos2::new(rect.center().x, rect.top() + pad + box_h / 2.0);
            let img_rect = Rect::from_center_size(center, drawn);
            painter.image(
                texture_id,
                img_rect,
                Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            let stub = Rect::from_min_size(
                Pos2::new(rect.left() + pad, rect.top() + pad),
                Vec2::new(tile_w - pad * 2.0, img_h - pad * 1.8),
            );
            painter.rect_filled(stub, 6.0, Color32::from_rgb(22, 27, 38));
            painter.text(
                stub.center(),
                Align2::CENTER_CENTER,
                "нет logo.jpg",
                FontId::proportional(14.0),
                Color32::from_rgb(90, 100, 120),
            );
        }

        let name = self.entries[index].name.clone();
        let text_w = (tile_w - 16.0).max(40.0);
        let galley = painter.layout(name, FontId::proportional(17.0), Color32::WHITE, text_w);
        let text_pos = Pos2::new(
            rect.center().x - galley.size().x / 2.0,
            rect.top() + img_h + 1.0,
        );
        painter.galley(text_pos, galley, Color32::WHITE);

        if selected || hovered {
            let color = if selected {
                Color32::from_rgb(255, 200, 80)
            } else {
                Color32::from_rgb(140, 160, 200)
            };
            let width = if selected { 3.0 } else { 1.5 };
            painter.rect_stroke(
                rect,
                10.0,
                Stroke::new(width, color),
                egui::StrokeKind::Inside,
            );
        }

        response.clicked()
    }

    /// Оверлеи поверх игры/каталога: кнопки выхода в правом верхнем углу,
    /// окно настроек джойстика и всплывающее уведомление.
    pub fn show_overlays(&mut self, ctx: &Context, has_player: bool, hotspot: bool) {
        if hotspot {
            // Когда меню программы раскрыто, кнопки сдвигаются под строку меню.
            let top_offset = if self.show_menu_override {
                crate::gui::MENU_HEIGHT as f32 + 6.0
            } else {
                6.0
            };
            egui::Area::new(Id::new("player_exit_area"))
                .order(Order::Foreground)
                .anchor(Align2::RIGHT_TOP, Vec2::new(-6.0, top_offset))
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if has_player {
                            let btn = egui::Button::new(RichText::new("В каталог").size(18.0))
                                .fill(Color32::from_rgb(36, 48, 70));
                            if ui.add(btn).clicked() {
                                let _ = self.event_loop.send_event(RuffleEvent::CloseFile);
                            }
                        }
                        let btn = egui::Button::new(RichText::new("Выход").size(18.0))
                            .fill(Color32::from_rgb(90, 36, 36));
                        if ui.add(btn).clicked() {
                            let _ = self.event_loop.send_event(RuffleEvent::ExitRequested);
                        }
                        let menu_fill = if self.show_menu_override {
                            Color32::from_rgb(120, 90, 30)
                        } else {
                            Color32::from_rgb(36, 48, 70)
                        };
                        let btn = egui::Button::new(RichText::new("Меню").size(18.0))
                            .fill(menu_fill);
                        if ui.add(btn).clicked() {
                            // Показываем/прячем верхнее меню программы.
                            self.show_menu_override = !self.show_menu_override;
                        }
                        let btn = egui::Button::new(RichText::new("Джойстик").size(18.0))
                            .fill(Color32::from_rgb(36, 48, 70));
                        if ui.add(btn).clicked() {
                            self.show_joystick = true;
                        }
                    });
                });
        }

        if self.show_joystick {
            self.joystick_window(ctx);
        }

        if let Some((message, shown_at)) = self.toast.clone() {
            if shown_at.elapsed() < Duration::from_secs(4) {
                egui::Area::new(Id::new("player_toast"))
                    .order(Order::Foreground)
                    .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 64.0))
                    .interactable(false)
                    .show(ctx, |ui| {
                        ui.label(
                            RichText::new(message)
                                .size(18.0)
                                .color(Color32::WHITE)
                                .background_color(Color32::from_rgb(30, 80, 40)),
                        );
                    });
                ctx.request_repaint_after(Duration::from_millis(200));
            } else {
                self.toast = None;
            }
        }
    }

    fn joystick_window(&mut self, ctx: &Context) {
        let mut open = self.show_joystick;
        let mut settings = self.preferences.launcher_settings();
        let mut changed = false;
        let mut save_now = false;
        let status = self.preferences.joystick_status();

        egui::Window::new("Джойстик")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_pos(Pos2::new(120.0, 70.0))
            .show(ctx, |ui| {
                ui.set_min_width(520.0);
                ui.label(RichText::new(format!("Геймпад: {status}")).size(16.0));
                ui.add_space(6.0);
                changed |= ui
                    .checkbox(
                        &mut settings.joystick_enabled,
                        RichText::new("Управление джойстиком").size(16.0),
                    )
                    .changed();
                ui.add_enabled_ui(settings.joystick_enabled, |ui| {
                    changed |= ui
                        .add(
                            egui::Slider::new(&mut settings.joystick_deadzone, 0.05..=0.60)
                                .fixed_decimals(2)
                                .text("Мёртвая зона"),
                        )
                        .changed();
                    changed |= ui
                        .add(
                            egui::Slider::new(&mut settings.joystick_sensitivity, 0.20..=3.00)
                                .fixed_decimals(2)
                                .text("Чувствительность"),
                        )
                        .changed();
                });
                ui.separator();
                ui.label(
                    RichText::new("Переназначение действий (нажмите на кнопку справа, чтобы выбрать другую):")
                        .strong(),
                );
                ui.add_enabled_ui(settings.joystick_enabled, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(320.0)
                        .show(ui, |ui| {
                            for action in PadAction::ALL {
                                ui.horizontal(|ui| {
                                    ui.label(action.label());
                                    let current = settings.buttons.get(&action).copied();
                                    let selected_text = current
                                        .map(|b| b.label())
                                        .unwrap_or("не назначено");
                                    egui::ComboBox::from_id_salt(("pad_action", action as usize))
                                        .selected_text(selected_text)
                                        .width(150.0)
                                        .show_ui(ui, |ui| {
                                            for button in PadButton::ALL {
                                                let is_current = current == Some(button);
                                                if ui.selectable_label(is_current, button.label()).clicked() {
                                                    // Если эта кнопка уже занята другим действием — меняемся местами.
                                                    if let Some(other) = PadAction::ALL.into_iter().find(|a| {
                                                        *a != action
                                                            && settings.buttons.get(a) == Some(&button)
                                                    }) {
                                                        if let Some(prev) = current {
                                                            settings.buttons.insert(other, prev);
                                                        } else {
                                                            settings.buttons.remove(&other);
                                                        }
                                                    }
                                                    settings.buttons.insert(action, button);
                                                    changed = true;
                                                }
                                            }
                                        });
                                });
                            }
                        });
                });
                ui.separator();
                ui.label(RichText::new("Прочее:").strong());
                ui.label("• левый стик — курсор мыши (скорость задаёт чувствительность)");
                ui.label("• активным становится первый геймпад, на котором появилась активность");
                ui.label("• изменения сохраняются в settings.ini кнопкой ниже или пунктом «Файл → Сохранить настройки»");
                ui.add_space(6.0);
                if ui
                    .button(RichText::new("Сохранить в settings.ini").size(16.0))
                    .clicked()
                {
                    save_now = true;
                }
            });

        if changed {
            self.preferences.set_launcher_settings(settings);
        }
        if save_now {
            match self.preferences.save_launcher_settings() {
                Ok(path) => {
                    tracing::info!("Настройки сохранены: {}", path.display());
                    self.toast(format!("Настройки сохранены: {}", path.display()));
                }
                Err(err) => {
                    tracing::error!("Не удалось сохранить настройки: {err}");
                    self.toast(format!("Не удалось сохранить настройки: {err}"));
                }
            }
        }
        self.show_joystick = open;
    }
}
