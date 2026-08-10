// Персонаж-питомец на обоях: позиция, форма тела (голова/тело/хвост),
// state-machine взаимодействия + автономное поведение (блуждание, сон,
// слежение взглядом за курсором) и сохранение позиции между запусками.
//
// Пишут в него: low-level mouse hook (hooks.rs) и поток idle-анимации
// (animation.rs). Читает WM_PAINT (main.rs).

use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
pub enum State {
    Idle,
    Hover,
    Pressed,
    Dragging,
}

#[derive(Clone, Copy, PartialEq)]
pub enum BodyPart {
    Head,
    Body,
    Tail,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Reaction {
    Happy,    // погладили по голове
    Content,  // погладили по телу
    Ticklish, // тронули хвост
}

pub struct Character {
    pub x: i32,
    pub y: i32,
    pub state: State,
    pub reaction: Option<(Reaction, Instant)>,
    grab_offset: (i32, i32),
    grab_start: (i32, i32),
    pressed_part: Option<BodyPart>,

    // Idle-анимация (дыхание/моргание) — обновляется потоком animation.rs.
    pub breath_phase: f32,
    pub blink: bool,

    // Автономное поведение.
    pub facing_dx: f32,             // направление блуждания: -1.0..1.0
    last_interaction: Option<Instant>,
    pub asleep: bool,
    bounds: (i32, i32),             // размер экрана, 0 = ещё не задан

    // Слежение взглядом: последняя точка курсора рядом (не обязательно
    // клик), None — курсор далеко, глаза смотрят прямо.
    pub look_target: Option<(i32, i32)>,
}

// Геометрия тела в координатах относительно (c.x, c.y) — это точка,
// на которой персонаж как бы "стоит".
pub const BODY_RADIUS: i32 = 55;
pub const HEAD_RADIUS: i32 = 38;
pub const HEAD_OFFSET_Y: i32 = 95;
pub const TAIL_OFFSET_X: i32 = 70;
pub const TAIL_RADIUS: i32 = 22;

const WANDER_DELAY: Duration = Duration::from_secs(4);
const SLEEP_DELAY: Duration = Duration::from_secs(25);
const WANDER_SPEED: f32 = 1.2;
const PROXIMITY_RADIUS_SQ: i32 = 220 * 220;

impl Character {
    const DRAG_THRESHOLD_SQ: i32 = 6 * 6;

    const fn new() -> Self {
        Self {
            x: 960,
            y: 620,
            state: State::Idle,
            reaction: None,
            grab_offset: (0, 0),
            grab_start: (0, 0),
            pressed_part: None,
            breath_phase: 0.0,
            blink: false,
            facing_dx: 1.0,
            last_interaction: None,
            asleep: false,
            bounds: (0, 0),
            look_target: None,
        }
    }

    pub fn head_center(&self) -> (i32, i32) {
        (self.x, self.y - HEAD_OFFSET_Y)
    }

    pub fn tail_center(&self) -> (i32, i32) {
        (self.x + TAIL_OFFSET_X, self.y - 10)
    }

    fn hit_part(&self, x: i32, y: i32) -> Option<BodyPart> {
        let (hx, hy) = self.head_center();
        if dist_sq(x, y, hx, hy) <= HEAD_RADIUS * HEAD_RADIUS {
            return Some(BodyPart::Head);
        }
        let (tx, ty) = self.tail_center();
        if dist_sq(x, y, tx, ty) <= TAIL_RADIUS * TAIL_RADIUS {
            return Some(BodyPart::Tail);
        }
        if dist_sq(x, y, self.x, self.y) <= BODY_RADIUS * BODY_RADIUS {
            return Some(BodyPart::Body);
        }
        None
    }

    fn contains_any(&self, x: i32, y: i32) -> bool {
        self.hit_part(x, y).is_some()
    }

    fn wake_up(&mut self) {
        self.last_interaction = Some(Instant::now());
        self.asleep = false;
    }
}

fn dist_sq(x1: i32, y1: i32, x2: i32, y2: i32) -> i32 {
    let dx = x1 - x2;
    let dy = y1 - y2;
    dx * dx + dy * dy
}

pub static CHARACTER: Mutex<Character> = Mutex::new(Character::new());

pub fn is_dragging() -> bool {
    CHARACTER.lock().unwrap().state == State::Dragging
}

/// Задаётся один раз при старте — нужно для блуждания (отскок от краёв).
pub fn set_bounds(width: i32, height: i32) {
    CHARACTER.lock().unwrap().bounds = (width, height);
}

/// Вызывать на WM_LBUTTONDOWN. true — персонажа схватили за какую-то
/// часть тела (дальше вызывающий не должен обрабатывать это как клик
/// по зоне).
pub fn on_mouse_down(x: i32, y: i32) -> bool {
    let mut c = CHARACTER.lock().unwrap();
    let Some(part) = c.hit_part(x, y) else { return false };
    c.grab_offset = (c.x - x, c.y - y);
    c.grab_start = (x, y);
    c.pressed_part = Some(part);
    c.state = State::Pressed;
    c.wake_up();
    true
}

/// Вызывать на WM_MOUSEMOVE. true — нужен redraw.
pub fn on_mouse_move(x: i32, y: i32) -> bool {
    let mut c = CHARACTER.lock().unwrap();
    match c.state {
        State::Dragging => {
            c.x = x + c.grab_offset.0;
            c.y = y + c.grab_offset.1;
            if c.bounds.0 > 0 {
                c.x = c.x.clamp(BODY_RADIUS, c.bounds.0 - BODY_RADIUS);
                c.y = c.y.clamp(HEAD_OFFSET_Y + HEAD_RADIUS, c.bounds.1 - BODY_RADIUS);
            }
            true
        }
        State::Pressed => {
            let dx = x - c.grab_start.0;
            let dy = y - c.grab_start.1;
            if dx * dx + dy * dy > Character::DRAG_THRESHOLD_SQ {
                c.state = State::Dragging;
                c.x = x + c.grab_offset.0;
                c.y = y + c.grab_offset.1;
            }
            true
        }
        State::Idle | State::Hover => {
            let now_hover = c.contains_any(x, y);
            let was_hover = c.state == State::Hover;
            c.state = if now_hover { State::Hover } else { State::Idle };

            // Слежение взглядом: курсор рядом (но не обязательно кликнули).
            let near = dist_sq(x, y, c.x, c.y) < PROXIMITY_RADIUS_SQ;
            c.look_target = if near { Some((x, y)) } else { None };

            if now_hover {
                c.wake_up();
            }
            was_hover != now_hover || near
        }
    }
}

/// Вызывать на WM_LBUTTONUP. true — нужен redraw.
pub fn on_mouse_up(x: i32, y: i32) -> bool {
    let mut c = CHARACTER.lock().unwrap();
    match c.state {
        State::Pressed => {
            // Отпустили почти там же, где нажали — засчитываем как
            // осознанное поглаживание конкретной части тела.
            let reaction = match c.pressed_part {
                Some(BodyPart::Head) => Reaction::Happy,
                Some(BodyPart::Tail) => Reaction::Ticklish,
                _ => Reaction::Content,
            };
            c.reaction = Some((reaction, Instant::now() + Duration::from_millis(700)));
            c.pressed_part = None;
            c.state = if c.contains_any(x, y) { State::Hover } else { State::Idle };
            c.wake_up();
            true
        }
        State::Dragging => {
            c.pressed_part = None;
            c.state = if c.contains_any(x, y) { State::Hover } else { State::Idle };
            c.wake_up();
            true
        }
        _ => false,
    }
}

/// Вызывается из потока idle-анимации каждые ~100мс: обновляет
/// дыхание/моргание и продвигает автономное поведение (блуждание, сон).
pub fn tick(breath_phase: f32, blink_frame: bool) {
    let mut c = CHARACTER.lock().unwrap();
    c.breath_phase = breath_phase;

    let last = *c.last_interaction.get_or_insert_with(Instant::now);
    let idle_for = last.elapsed();

    c.asleep = idle_for > SLEEP_DELAY;
    c.blink = c.asleep || blink_frame; // во сне глаза всегда закрыты

    if c.asleep {
        return;
    }

    // Блуждание — только если давно не трогали, никуда не тащат и
    // границы экрана уже известны.
    if c.state == State::Idle && idle_for > WANDER_DELAY && c.bounds.0 > 0 {
        let (screen_w, _) = c.bounds;
        let margin = BODY_RADIUS + TAIL_OFFSET_X + TAIL_RADIUS;
        let step = (c.facing_dx * WANDER_SPEED) as i32;
        c.x += step;
        if c.x < margin {
            c.x = margin;
            c.facing_dx = c.facing_dx.abs();
        } else if c.x > screen_w - margin {
            c.x = screen_w - margin;
            c.facing_dx = -c.facing_dx.abs();
        }
    }
}

/// Сохраняет текущую позицию в простой текстовый файл "x y".
pub fn save_position(path: &str) {
    let c = CHARACTER.lock().unwrap();
    let _ = std::fs::write(path, format!("{} {}", c.x, c.y));
}

/// Загружает позицию из файла, если он существует и читается —
/// иначе персонаж остаётся на позиции по умолчанию.
pub fn load_position(path: &str) {
    let Ok(content) = std::fs::read_to_string(path) else { return };
    let mut parts = content.split_whitespace();
    let x = parts.next().and_then(|s| s.parse::<i32>().ok());
    let y = parts.next().and_then(|s| s.parse::<i32>().ok());
    if let (Some(x), Some(y)) = (x, y) {
        let mut c = CHARACTER.lock().unwrap();
        c.x = x;
        c.y = y;
    }
}