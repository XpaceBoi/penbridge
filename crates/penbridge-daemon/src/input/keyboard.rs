//! Virtual keyboard & relative wheel device for Express Key shortcuts and iPad touch gestures.

use std::collections::BTreeSet;
use std::io;

use penbridge_proto::{GestureKind, InputKind, KeyAction, PenPacket, PenTool};

use super::mouse::VirtualMouse;
use super::tablet::{EventEmitter, VirtualTablet};
use super::uinput_sys::*;

const ROTATE_ORBIT_RADIUS: f32 = 0.22;
const ROTATE_START_THETA: f32 = -std::f32::consts::FRAC_PI_2;

pub struct VirtualKeyboard<E: EventEmitter = UinputDevice> {
    emitter: E,
    held_keys: BTreeSet<u16>,
    gesture_ctrl_held: bool,
    gesture_shift_held: bool,
    gesture_space_held: bool,
    active_tablet_gesture: Option<GestureKind>,
    gesture_anchor: (f32, f32),
    gesture_pos: (f32, f32),
    rotate_theta: f32,
    key_rotate_accum: i32,
    key_zoom_accum: i32,
}

impl VirtualKeyboard<UinputDevice> {
    pub fn create() -> io::Result<Self> {
        let dev = UinputDevice::open()?;
        dev.set_evbit(EV_KEY)?;
        dev.set_evbit(EV_SYN)?;

        for key in ALL_SUPPORTED_KEYS {
            dev.set_keybit(*key)?;
        }

        dev.create("PenBridge Virtual Keys", 0x056a, 0x5043)?;
        Ok(Self {
            emitter: dev,
            held_keys: BTreeSet::new(),
            gesture_ctrl_held: false,
            gesture_shift_held: false,
            gesture_space_held: false,
            active_tablet_gesture: None,
            gesture_anchor: (0.5, 0.5),
            gesture_pos: (0.5, 0.5),
            rotate_theta: ROTATE_START_THETA,
            key_rotate_accum: 0,
            key_zoom_accum: 0,
        })
    }
}

impl<E: EventEmitter> Drop for VirtualKeyboard<E> {
    fn drop(&mut self) {
        let _ = self.release_all_keys();
    }
}

impl<E: EventEmitter> VirtualKeyboard<E> {
    #[cfg(test)]
    pub fn with_emitter(emitter: E) -> Self {
        Self {
            emitter,
            held_keys: BTreeSet::new(),
            gesture_ctrl_held: false,
            gesture_shift_held: false,
            gesture_space_held: false,
            active_tablet_gesture: None,
            gesture_anchor: (0.5, 0.5),
            gesture_pos: (0.5, 0.5),
            rotate_theta: ROTATE_START_THETA,
            key_rotate_accum: 0,
            key_zoom_accum: 0,
        }
    }

    #[cfg(test)]
    pub fn handle_gesture(&mut self, pkt: &PenPacket) -> io::Result<()> {
        self.handle_gesture_with_devices::<E, E>(pkt, None, None)
    }

    pub fn has_active_gesture(&self) -> bool {
        self.active_tablet_gesture.is_some()
            || self.gesture_ctrl_held
            || self.gesture_shift_held
            || self.gesture_space_held
    }

    pub fn release_all_keys(&mut self) -> io::Result<()> {
        self.gesture_ctrl_held = false;
        self.gesture_shift_held = false;
        self.gesture_space_held = false;
        self.active_tablet_gesture = None;
        self.rotate_theta = ROTATE_START_THETA;
        self.key_rotate_accum = 0;
        self.key_zoom_accum = 0;

        if self.held_keys.is_empty() {
            return Ok(());
        }
        let codes: Vec<u16> = self.held_keys.iter().copied().collect();
        self.held_keys.clear();
        let mut events: Vec<InputEvent> = codes
            .into_iter()
            .map(|c| InputEvent::new(EV_KEY, c, 0))
            .collect();
        events.push(InputEvent::syn());
        self.emitter.emit(&events)
    }

    pub fn release_all_with_devices<T: EventEmitter, M: EventEmitter>(
        &mut self,
        tablet: Option<&mut VirtualTablet<T>>,
        mouse: Option<&mut VirtualMouse<M>>,
    ) -> io::Result<()> {
        self.release_all_keys()?;
        if let Some(t) = tablet {
            t.release_all()?;
        }
        if let Some(m) = mouse {
            m.release_all()?;
        }
        Ok(())
    }

    pub fn release_active_gesture<T: EventEmitter, M: EventEmitter>(
        &mut self,
        tablet: Option<&mut VirtualTablet<T>>,
        mouse: Option<&mut VirtualMouse<M>>,
    ) -> io::Result<()> {
        if self.active_tablet_gesture.take().is_some() {
            if let Some(t) = tablet {
                t.handle_packet(&tablet_pkt(InputKind::PenUp, 0, 0, self.gesture_pos.0, self.gesture_pos.1, 0.0))?;
            }
        }
        self.rotate_theta = ROTATE_START_THETA;
        self.key_rotate_accum = 0;
        self.key_zoom_accum = 0;
        self.set_gesture_modifiers(false, false, false)?;
        if let Some(m) = mouse {
            m.release_all()?;
        }
        Ok(())
    }

    fn set_gesture_modifiers(&mut self, ctrl: bool, shift: bool, space: bool) -> io::Result<()> {
        let mut events = Vec::new();
        if self.gesture_space_held != space {
            events.push(InputEvent::new(EV_KEY, KEY_SPACE, i32::from(space)));
            self.gesture_space_held = space;
            if space {
                self.held_keys.insert(KEY_SPACE);
            } else {
                self.held_keys.remove(&KEY_SPACE);
            }
        }
        if self.gesture_shift_held != shift {
            events.push(InputEvent::new(EV_KEY, KEY_LEFTSHIFT, i32::from(shift)));
            self.gesture_shift_held = shift;
            if shift {
                self.held_keys.insert(KEY_LEFTSHIFT);
            } else {
                self.held_keys.remove(&KEY_LEFTSHIFT);
            }
        }
        if self.gesture_ctrl_held != ctrl {
            events.push(InputEvent::new(EV_KEY, KEY_LEFTCTRL, i32::from(ctrl)));
            self.gesture_ctrl_held = ctrl;
            if ctrl {
                self.held_keys.insert(KEY_LEFTCTRL);
            } else {
                self.held_keys.remove(&KEY_LEFTCTRL);
            }
        }
        if !events.is_empty() {
            events.push(InputEvent::syn());
            self.emitter.emit(&events)?;
        }
        Ok(())
    }

    pub fn handle_gesture_with_devices<T: EventEmitter, M: EventEmitter>(
        &mut self,
        pkt: &PenPacket,
        tablet: Option<&mut VirtualTablet<T>>,
        mut mouse: Option<&mut VirtualMouse<M>>,
    ) -> io::Result<()> {
        let Some(gesture) = GestureKind::from_u8(pkt.flags) else {
            return Ok(());
        };
        let profile = pkt.buttons; // 0 = universal (default), 1 = tablet (Krita Space+Drag), 2 = keys

        match gesture {
            GestureKind::Undo => {
                self.release_active_gesture(tablet, mouse)?;
                self.tap_chord(&[KEY_LEFTCTRL, KEY_Z])
            }
            GestureKind::Redo => {
                self.release_active_gesture(tablet, mouse)?;
                self.tap_chord(&[KEY_LEFTCTRL, KEY_LEFTSHIFT, KEY_Z])
            }
            GestureKind::GestureEnd => self.release_active_gesture(tablet, mouse),
            GestureKind::CursorMove => {
                if self.has_active_gesture() {
                    self.release_active_gesture(tablet, mouse.as_deref_mut())?;
                }
                if let Some(m) = mouse {
                    m.move_abs(pkt.x_norm, pkt.y_norm)
                } else {
                    Ok(())
                }
            }
            GestureKind::TapClick => {
                self.release_active_gesture(tablet, mouse.as_deref_mut())?;
                if let Some(m) = mouse {
                    m.click_left(pkt.x_norm, pkt.y_norm)
                } else {
                    Ok(())
                }
            }
            GestureKind::DoubleClick => {
                self.release_active_gesture(tablet, mouse.as_deref_mut())?;
                if let Some(m) = mouse {
                    m.double_click_left(pkt.x_norm, pkt.y_norm)
                } else {
                    Ok(())
                }
            }
            GestureKind::RightClick => {
                self.release_active_gesture(tablet, mouse.as_deref_mut())?;
                if let Some(m) = mouse {
                    m.click_right(pkt.x_norm, pkt.y_norm)
                } else {
                    Ok(())
                }
            }
            GestureKind::Pan | GestureKind::Rotate | GestureKind::Zoom => {
                if profile == 0 {
                    if gesture == GestureKind::Rotate {
                        if let Some(t) = tablet {
                            return self.handle_tablet_canvas_gesture(gesture, pkt, t);
                        }
                    }
                    return self.handle_scroll_gesture(gesture, pkt, tablet, mouse);
                }
                if profile == 2 && matches!(gesture, GestureKind::Rotate | GestureKind::Zoom) {
                    return self.handle_key_step_gesture(gesture, pkt, tablet, mouse);
                }
                if let Some(t) = tablet {
                    return self.handle_tablet_canvas_gesture(gesture, pkt, t);
                }
                self.handle_scroll_gesture::<T, M>(gesture, pkt, None, mouse)
            }
        }
    }

    fn handle_tablet_canvas_gesture<T: EventEmitter>(
        &mut self,
        gesture: GestureKind,
        pkt: &PenPacket,
        tablet: &mut VirtualTablet<T>,
    ) -> io::Result<()> {
        let (ctrl, shift, space) = match gesture {
            GestureKind::Pan => (false, false, true),
            GestureKind::Rotate => (false, true, true),
            GestureKind::Zoom => {
                if pkt.tilt_y == 0 {
                    return Ok(());
                }
                (true, false, true)
            }
            _ => return Ok(()),
        };

        if self.active_tablet_gesture != Some(gesture) {
            if self.active_tablet_gesture.is_some() {
                tablet.handle_packet(&tablet_pkt(
                    InputKind::PenUp,
                    0,
                    1, // stay in proximity while switching gesture mode
                    self.gesture_pos.0,
                    self.gesture_pos.1,
                    0.0,
                ))?;
            }
            match gesture {
                GestureKind::Rotate => {
                    self.rotate_theta = ROTATE_START_THETA;
                    let ax = 0.5 + ROTATE_ORBIT_RADIUS * self.rotate_theta.cos();
                    let ay = 0.5 + ROTATE_ORBIT_RADIUS * self.rotate_theta.sin();
                    self.gesture_anchor = (ax, ay);
                    self.gesture_pos = (ax, ay);
                }
                GestureKind::Zoom => {
                    self.gesture_anchor = (0.5, 0.5);
                    self.gesture_pos = (0.5, 0.5);
                }
                GestureKind::Pan => {
                    let ax = if pkt.x_norm > 0.01 && pkt.x_norm < 0.99 {
                        pkt.x_norm
                    } else {
                        0.5
                    }
                    .clamp(0.25, 0.75);
                    let ay = if pkt.y_norm > 0.01 && pkt.y_norm < 0.99 {
                        pkt.y_norm
                    } else {
                        0.5
                    }
                    .clamp(0.25, 0.75);
                    self.gesture_anchor = (ax, ay);
                    self.gesture_pos = (ax, ay);
                }
                _ => {}
            }

            // Position cursor on canvas, assert Space/Shift/Ctrl in separate batch BEFORE BTN_TOUCH=1
            tablet.handle_packet(&tablet_pkt(
                InputKind::PenHover,
                0,
                0,
                self.gesture_pos.0,
                self.gesture_pos.1,
                0.0,
            ))?;
            self.set_gesture_modifiers(ctrl, shift, space)?;
            #[cfg(not(test))]
            std::thread::sleep(std::time::Duration::from_millis(2));
            tablet.handle_packet(&tablet_pkt(
                InputKind::PenDown,
                1,
                0,
                self.gesture_pos.0,
                self.gesture_pos.1,
                0.5,
            ))?;
            self.active_tablet_gesture = Some(gesture);
        }

        if gesture == GestureKind::Rotate {
            if pkt.tilt_x != 0 {
                self.rotate_theta += pkt.tilt_x as f32 / 1000.0;
                self.gesture_pos = (
                    0.5 + ROTATE_ORBIT_RADIUS * self.rotate_theta.cos(),
                    0.5 + ROTATE_ORBIT_RADIUS * self.rotate_theta.sin(),
                );
                tablet.handle_packet(&tablet_pkt(
                    InputKind::PenMove,
                    1,
                    0,
                    self.gesture_pos.0,
                    self.gesture_pos.1,
                    0.5,
                ))?;
            }
            return Ok(());
        }

        let (dnx, dny) = match gesture {
            GestureKind::Pan => (pkt.tilt_x as f32 / 1920.0, pkt.tilt_y as f32 / 1080.0),
            GestureKind::Zoom => (0.0, -(pkt.tilt_y as f32) / 900.0),
            _ => (0.0, 0.0),
        };

        if dnx != 0.0 || dny != 0.0 {
            let next_x = self.gesture_pos.0 + dnx;
            let next_y = self.gesture_pos.1 + dny;
            if !(0.05..=0.95).contains(&next_x) || !(0.05..=0.95).contains(&next_y) {
                tablet.handle_packet(&tablet_pkt(
                    InputKind::PenUp,
                    0,
                    1,
                    self.gesture_pos.0,
                    self.gesture_pos.1,
                    0.0,
                ))?;
                self.gesture_pos = self.gesture_anchor;
                tablet.handle_packet(&tablet_pkt(
                    InputKind::PenHover,
                    0,
                    0,
                    self.gesture_pos.0,
                    self.gesture_pos.1,
                    0.0,
                ))?;
                tablet.handle_packet(&tablet_pkt(
                    InputKind::PenDown,
                    1,
                    0,
                    self.gesture_pos.0,
                    self.gesture_pos.1,
                    0.5,
                ))?;
                self.gesture_pos = (
                    (self.gesture_pos.0 + dnx).clamp(0.05, 0.95),
                    (self.gesture_pos.1 + dny).clamp(0.05, 0.95),
                );
            } else {
                self.gesture_pos = (next_x, next_y);
            }
            tablet.handle_packet(&tablet_pkt(
                InputKind::PenMove,
                1,
                0,
                self.gesture_pos.0,
                self.gesture_pos.1,
                0.5,
            ))?;
        }
        Ok(())
    }

    fn handle_key_step_gesture<T: EventEmitter, M: EventEmitter>(
        &mut self,
        gesture: GestureKind,
        pkt: &PenPacket,
        tablet: Option<&mut VirtualTablet<T>>,
        mouse: Option<&mut VirtualMouse<M>>,
    ) -> io::Result<()> {
        if self.active_tablet_gesture.is_some() {
            self.release_active_gesture(tablet, mouse)?;
        }
        match gesture {
            GestureKind::Rotate => {
                self.key_rotate_accum += pkt.tilt_x as i32;
                while self.key_rotate_accum >= 260 {
                    self.key_rotate_accum -= 260;
                    self.tap_chord(&[KEY_6])?;
                }
                while self.key_rotate_accum <= -260 {
                    self.key_rotate_accum += 260;
                    self.tap_chord(&[KEY_4])?;
                }
                Ok(())
            }
            GestureKind::Zoom => {
                self.key_zoom_accum += pkt.tilt_y as i32;
                while self.key_zoom_accum >= 24 {
                    self.key_zoom_accum -= 24;
                    self.tap_chord(&[KEY_LEFTCTRL, KEY_EQUAL])?;
                }
                while self.key_zoom_accum <= -24 {
                    self.key_zoom_accum += 24;
                    self.tap_chord(&[KEY_LEFTCTRL, KEY_MINUS])?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn handle_scroll_gesture<T: EventEmitter, M: EventEmitter>(
        &mut self,
        gesture: GestureKind,
        pkt: &PenPacket,
        tablet: Option<&mut VirtualTablet<T>>,
        mut mouse: Option<&mut VirtualMouse<M>>,
    ) -> io::Result<()> {
        if self.active_tablet_gesture.is_some() {
            self.release_active_gesture(tablet, mouse.as_deref_mut())?;
        }
        match gesture {
            GestureKind::Pan => {
                let dx = (pkt.tilt_x as i32) * 4;
                let dy = (pkt.tilt_y as i32) * 4;
                self.set_gesture_modifiers(false, false, false)?;
                if let Some(m) = mouse {
                    m.set_middle_button(false)?;
                    m.move_abs(pkt.x_norm, pkt.y_norm)?;
                    m.scroll(dx, dy)
                } else {
                    self.emit_rel_scroll(dx, dy)
                }
            }
            GestureKind::Rotate => {
                let dx = pkt.tilt_x as i32;
                let dy = pkt.tilt_y as i32;
                self.set_gesture_modifiers(false, true, false)?;
                if let Some(m) = mouse {
                    m.set_middle_button(true)?;
                    m.move_rel(dx, dy)
                } else {
                    Ok(())
                }
            }
            GestureKind::Zoom => {
                let delta = (pkt.tilt_y as i32) * 4;
                if delta == 0 {
                    return Ok(());
                }
                if let Some(ref mut m) = mouse {
                    m.set_middle_button(false)?;
                    m.move_abs(pkt.x_norm, pkt.y_norm)?;
                }
                self.set_gesture_modifiers(true, false, false)?;
                if let Some(m) = mouse {
                    m.scroll(0, delta)
                } else {
                    self.emit_rel_scroll(0, delta)
                }
            }
            _ => Ok(()),
        }
    }

    fn emit_rel_scroll(&mut self, dx: i32, dy: i32) -> io::Result<()> {
        let mut events = Vec::new();
        if dx != 0 {
            events.push(InputEvent::new(EV_REL, REL_HWHEEL_HI_RES, dx));
            if dx.abs() >= 120 {
                events.push(InputEvent::new(EV_REL, REL_HWHEEL, dx / 120));
            }
        }
        if dy != 0 {
            events.push(InputEvent::new(EV_REL, REL_WHEEL_HI_RES, dy));
            if dy.abs() >= 120 {
                events.push(InputEvent::new(EV_REL, REL_WHEEL, dy / 120));
            }
        }
        if !events.is_empty() {
            events.push(InputEvent::syn());
            self.emitter.emit(&events)?;
        }
        Ok(())
    }

    pub fn handle_named_chord(&mut self, key_names: &[String], action: &str) -> io::Result<()> {
        let codes: Vec<u16> = key_names.iter().filter_map(|k| map_key_name(k)).collect();
        if codes.is_empty() {
            return Ok(());
        }
        match action {
            "down" => self.press_keys(&codes, true),
            "up" => self.press_keys(&codes, false),
            _ => self.tap_chord(&codes),
        }
    }

    pub fn handle_binary_key_chord(&mut self, pkt: &PenPacket) -> io::Result<()> {
        let Some(action) = KeyAction::from_u8(pkt.flags) else {
            return Ok(());
        };
        let keycode = pkt.x_norm as u16;
        let mod_mask = pkt.y_norm as u16;
        let mut codes = Vec::with_capacity(4);
        if (mod_mask & 1) != 0 {
            codes.push(KEY_LEFTCTRL);
        }
        if (mod_mask & 2) != 0 {
            codes.push(KEY_LEFTSHIFT);
        }
        if (mod_mask & 4) != 0 {
            codes.push(KEY_LEFTALT);
        }
        if (mod_mask & 8) != 0 {
            codes.push(KEY_LEFTMETA);
        }
        if keycode > 0 {
            codes.push(keycode);
        }
        if codes.is_empty() {
            return Ok(());
        }
        match action {
            KeyAction::Tap => self.tap_chord(&codes),
            KeyAction::Down => self.press_keys(&codes, true),
            KeyAction::Up => self.press_keys(&codes, false),
        }
    }

    fn press_keys(&mut self, codes: &[u16], down: bool) -> io::Result<()> {
        let val = i32::from(down);
        let mut events: Vec<InputEvent> = if down {
            for &c in codes {
                self.held_keys.insert(c);
            }
            codes.iter().map(|&c| InputEvent::new(EV_KEY, c, val)).collect()
        } else {
            for &c in codes {
                self.held_keys.remove(&c);
            }
            codes.iter().rev().map(|&c| InputEvent::new(EV_KEY, c, val)).collect()
        };
        events.push(InputEvent::syn());
        self.emitter.emit(&events)
    }

    fn tap_chord(&mut self, codes: &[u16]) -> io::Result<()> {
        let mut events = Vec::with_capacity(codes.len() * 2 + 2);
        for &c in codes {
            events.push(InputEvent::new(EV_KEY, c, 1));
        }
        events.push(InputEvent::syn());
        for &c in codes.iter().rev() {
            events.push(InputEvent::new(EV_KEY, c, 0));
        }
        events.push(InputEvent::syn());
        self.emitter.emit(&events)
    }
}

fn tablet_pkt(
    kind: InputKind,
    buttons: u8,
    flags: u8,
    x_norm: f32,
    y_norm: f32,
    pressure: f32,
) -> PenPacket {
    PenPacket {
        kind,
        tool: PenTool::Pen,
        buttons,
        flags,
        x_norm,
        y_norm,
        pressure,
        tilt_x: 0,
        tilt_y: 0,
        seq: 0,
    }
}

pub fn map_key_name(name: &str) -> Option<u16> {
    match name.trim().to_ascii_lowercase().as_str() {
        "ctrl" | "control" | "lctrl" => Some(KEY_LEFTCTRL),
        "shift" | "lshift" => Some(KEY_LEFTSHIFT),
        "alt" | "lalt" => Some(KEY_LEFTALT),
        "meta" | "super" | "cmd" => Some(KEY_LEFTMETA),
        "space" | " " => Some(KEY_SPACE),
        "tab" => Some(KEY_TAB),
        "esc" | "escape" => Some(KEY_ESC),
        "enter" | "return" => Some(KEY_ENTER),
        "backspace" => Some(KEY_BACKSPACE),
        "delete" | "del" => Some(KEY_DELETE),
        "[" | "bracketleft" => Some(KEY_LEFTBRACE),
        "]" | "bracketright" => Some(KEY_RIGHTBRACE),
        "-" | "minus" => Some(KEY_MINUS),
        "=" | "+" | "equal" | "plus" => Some(KEY_EQUAL),
        "," | "comma" => Some(KEY_COMMA),
        "." | "period" => Some(KEY_DOT),
        "/" | "slash" => Some(KEY_SLASH),
        "a" => Some(KEY_A),
        "b" => Some(KEY_B),
        "c" => Some(KEY_C),
        "d" => Some(KEY_D),
        "e" => Some(KEY_E),
        "f" => Some(KEY_F),
        "g" => Some(KEY_G),
        "h" => Some(KEY_H),
        "i" => Some(KEY_I),
        "j" => Some(KEY_J),
        "k" => Some(KEY_K),
        "l" => Some(KEY_L),
        "m" => Some(KEY_M),
        "n" => Some(KEY_N),
        "o" => Some(KEY_O),
        "p" => Some(KEY_P),
        "q" => Some(KEY_Q),
        "r" => Some(KEY_R),
        "s" => Some(KEY_S),
        "t" => Some(KEY_T),
        "u" => Some(KEY_U),
        "v" => Some(KEY_V),
        "w" => Some(KEY_W),
        "x" => Some(KEY_X),
        "y" => Some(KEY_Y),
        "z" => Some(KEY_Z),
        "0" => Some(KEY_0),
        "1" => Some(KEY_1),
        "2" => Some(KEY_2),
        "3" => Some(KEY_3),
        "4" => Some(KEY_4),
        "5" => Some(KEY_5),
        "6" => Some(KEY_6),
        "7" => Some(KEY_7),
        "8" => Some(KEY_8),
        "9" => Some(KEY_9),
        _ => None,
    }
}

const ALL_SUPPORTED_KEYS: &[u16] = &[
    KEY_ESC, KEY_1, KEY_2, KEY_3, KEY_4, KEY_5, KEY_6, KEY_7, KEY_8, KEY_9, KEY_0, KEY_MINUS,
    KEY_EQUAL, KEY_BACKSPACE, KEY_TAB, KEY_Q, KEY_W, KEY_E, KEY_R, KEY_T, KEY_Y, KEY_U, KEY_I,
    KEY_O, KEY_P, KEY_LEFTBRACE, KEY_RIGHTBRACE, KEY_ENTER, KEY_LEFTCTRL, KEY_A, KEY_S, KEY_D,
    KEY_F, KEY_G, KEY_H, KEY_J, KEY_K, KEY_L, KEY_LEFTSHIFT, KEY_Z, KEY_X, KEY_C, KEY_V, KEY_B,
    KEY_N, KEY_M, KEY_COMMA, KEY_DOT, KEY_SLASH, KEY_LEFTALT, KEY_SPACE, KEY_DELETE, KEY_LEFTMETA,
];

#[cfg(test)]
mod tests {
    use super::*;
    use penbridge_proto::{InputKind, PenTool};

    #[derive(Default)]
    struct MockEmitter {
        events: Vec<InputEvent>,
    }

    impl EventEmitter for MockEmitter {
        fn emit(&mut self, events: &[InputEvent]) -> io::Result<()> {
            self.events.extend_from_slice(events);
            Ok(())
        }
    }

    #[test]
    fn undo_gesture_taps_ctrl_z() {
        let mut kb = VirtualKeyboard::with_emitter(MockEmitter::default());
        kb.handle_gesture(&PenPacket {
            kind: InputKind::GestureAction,
            tool: PenTool::Pen,
            buttons: 0,
            flags: GestureKind::Undo as u8,
            x_norm: 0.0,
            y_norm: 0.0,
            pressure: 0.0,
            tilt_x: 0,
            tilt_y: 0,
            seq: 1,
        })
        .unwrap();

        assert_eq!(
            kb.emitter.events,
            vec![
                InputEvent::new(EV_KEY, KEY_LEFTCTRL, 1),
                InputEvent::new(EV_KEY, KEY_Z, 1),
                InputEvent::syn(),
                InputEvent::new(EV_KEY, KEY_Z, 0),
                InputEvent::new(EV_KEY, KEY_LEFTCTRL, 0),
                InputEvent::syn(),
            ]
        );
    }

    #[test]
    fn named_chord_maps_krita_brush_and_size() {
        let mut kb = VirtualKeyboard::with_emitter(MockEmitter::default());
        kb.handle_named_chord(&["Ctrl".into(), "Shift".into(), "Z".into()], "tap")
            .unwrap();
        assert!(kb.emitter.events.contains(&InputEvent::new(EV_KEY, KEY_LEFTSHIFT, 1)));
        assert!(kb.emitter.events.contains(&InputEvent::new(EV_KEY, KEY_Z, 0)));
    }

    fn gesture_pkt(kind: GestureKind, buttons: u8, dx: i16, dy: i16) -> PenPacket {
        PenPacket {
            kind: InputKind::GestureAction,
            tool: PenTool::Pen,
            buttons,
            flags: kind as u8,
            x_norm: 0.5,
            y_norm: 0.5,
            pressure: 0.0,
            tilt_x: dx,
            tilt_y: dy,
            seq: 1,
        }
    }

    #[derive(Default)]
    struct MockTabletEmitter {
        batches: Vec<Vec<InputEvent>>,
    }

    impl EventEmitter for MockTabletEmitter {
        fn emit(&mut self, events: &[InputEvent]) -> io::Result<()> {
            self.batches.push(events.to_vec());
            Ok(())
        }
    }

    #[test]
    fn tablet_canvas_gestures_hold_modifiers_before_touch_and_release_cleanly() {
        use super::super::tablet::OutputGeometry;

        let mut kb = VirtualKeyboard::with_emitter(MockEmitter::default());
        let mut tablet = VirtualTablet::with_emitter(MockTabletEmitter::default(), OutputGeometry::default());
        let mut mouse = VirtualMouse::with_emitter(MockEmitter::default());

        // Tablet profile (buttons=1): Pan -> Space held, tablet Hover -> Down -> Move
        kb.handle_gesture_with_devices(&gesture_pkt(GestureKind::Pan, 1, 100, -50), Some(&mut tablet), Some(&mut mouse))
            .unwrap();
        assert!(kb.emitter.events.contains(&InputEvent::new(EV_KEY, KEY_SPACE, 1)));
        assert!(tablet.emitter.batches[0].contains(&InputEvent::new(EV_KEY, BTN_TOOL_PEN, 1)));
        assert!(tablet.emitter.batches[0].contains(&InputEvent::new(EV_KEY, BTN_TOUCH, 0)));
        assert!(tablet.emitter.batches[1].contains(&InputEvent::new(EV_KEY, BTN_TOUCH, 1)));
        assert!(tablet.emitter.batches.len() >= 3);

        // Rotate -> Shift + Space held, tablet stays in touch and drags along orbit
        kb.handle_gesture_with_devices(&gesture_pkt(GestureKind::Rotate, 1, 120, 0), Some(&mut tablet), Some(&mut mouse))
            .unwrap();
        assert!(kb.emitter.events.contains(&InputEvent::new(EV_KEY, KEY_LEFTSHIFT, 1)));
        assert!(kb.emitter.events.contains(&InputEvent::new(EV_KEY, KEY_SPACE, 1)));

        // Zoom -> Ctrl + Space held (Shift released)
        kb.handle_gesture_with_devices(&gesture_pkt(GestureKind::Zoom, 1, 0, 100), Some(&mut tablet), Some(&mut mouse))
            .unwrap();
        assert!(kb.emitter.events.contains(&InputEvent::new(EV_KEY, KEY_LEFTSHIFT, 0)));
        assert!(kb.emitter.events.contains(&InputEvent::new(EV_KEY, KEY_LEFTCTRL, 1)));

        // GestureEnd -> tablet PenUp + release Ctrl & Space
        kb.handle_gesture_with_devices(&gesture_pkt(GestureKind::GestureEnd, 1, 0, 0), Some(&mut tablet), Some(&mut mouse))
            .unwrap();
        let last_tablet = tablet.emitter.batches.last().unwrap();
        assert!(last_tablet.contains(&InputEvent::new(EV_KEY, BTN_TOUCH, 0)));
        assert!(last_tablet.contains(&InputEvent::new(EV_KEY, BTN_TOOL_PEN, 0)));
        assert!(kb.emitter.events.contains(&InputEvent::new(EV_KEY, KEY_LEFTCTRL, 0)));
        assert!(kb.emitter.events.contains(&InputEvent::new(EV_KEY, KEY_SPACE, 0)));
    }

    #[test]
    fn universal_profile_routes_clicks_cursor_scroll_and_zoom_to_virtual_pointer() {
        use super::super::tablet::OutputGeometry;

        let mut kb = VirtualKeyboard::with_emitter(MockEmitter::default());
        let mut tablet = VirtualTablet::with_emitter(MockTabletEmitter::default(), OutputGeometry::default());
        let mut mouse = VirtualMouse::with_emitter(MockEmitter::default());

        // Universal profile (buttons=0): 1-finger CursorMove, TapClick, DoubleClick, RightClick
        kb.handle_gesture_with_devices(&gesture_pkt(GestureKind::CursorMove, 0, 0, 0), Some(&mut tablet), Some(&mut mouse))
            .unwrap();
        kb.handle_gesture_with_devices(&gesture_pkt(GestureKind::TapClick, 0, 0, 0), Some(&mut tablet), Some(&mut mouse))
            .unwrap();
        kb.handle_gesture_with_devices(&gesture_pkt(GestureKind::DoubleClick, 0, 0, 0), Some(&mut tablet), Some(&mut mouse))
            .unwrap();
        kb.handle_gesture_with_devices(&gesture_pkt(GestureKind::RightClick, 0, 0, 0), Some(&mut tablet), Some(&mut mouse))
            .unwrap();

        assert_eq!(
            mouse.emitter.events.iter().filter(|e| **e == InputEvent::new(EV_KEY, BTN_LEFT, 1)).count(),
            3
        );
        assert_eq!(
            mouse.emitter.events.iter().filter(|e| **e == InputEvent::new(EV_KEY, BTN_RIGHT, 1)).count(),
            1
        );

        // 2-finger Pan -> moves pointer + REL_WHEEL scroll
        kb.handle_gesture_with_devices(&gesture_pkt(GestureKind::Pan, 0, 0, 35), Some(&mut tablet), Some(&mut mouse))
            .unwrap();
        assert!(mouse.emitter.events.contains(&InputEvent::new(EV_REL, REL_WHEEL, 1)));

        // 2-finger Zoom -> holds Ctrl + REL_WHEEL scroll
        kb.handle_gesture_with_devices(&gesture_pkt(GestureKind::Zoom, 0, 0, 35), Some(&mut tablet), Some(&mut mouse))
            .unwrap();
        assert!(kb.emitter.events.contains(&InputEvent::new(EV_KEY, KEY_LEFTCTRL, 1)));
        kb.handle_gesture_with_devices(&gesture_pkt(GestureKind::GestureEnd, 0, 0, 0), Some(&mut tablet), Some(&mut mouse))
            .unwrap();
        assert!(kb.emitter.events.contains(&InputEvent::new(EV_KEY, KEY_LEFTCTRL, 0)));
    }

    #[test]
    fn key_and_tablet_profiles_work_as_configured() {
        let mut kb = VirtualKeyboard::with_emitter(MockEmitter::default());
        let mut mouse = VirtualMouse::with_emitter(MockEmitter::default());

        // Keys profile (buttons=2): Rotate taps '6' on 260 mrad, Zoom taps Ctrl+'=' on 24 px
        kb.handle_gesture_with_devices(&gesture_pkt(GestureKind::Rotate, 2, 270, 0), None::<&mut VirtualTablet<MockTabletEmitter>>, Some(&mut mouse))
            .unwrap();
        assert!(kb.emitter.events.contains(&InputEvent::new(EV_KEY, KEY_6, 1)));
        kb.handle_gesture_with_devices(&gesture_pkt(GestureKind::Zoom, 2, 0, 30), None::<&mut VirtualTablet<MockTabletEmitter>>, Some(&mut mouse))
            .unwrap();
        assert!(kb.emitter.events.contains(&InputEvent::new(EV_KEY, KEY_EQUAL, 1)));
    }

    #[test]
    fn rotate_orbits_smoothly_around_center_without_edge_jumps() {
        use super::super::tablet::OutputGeometry;

        let mut kb = VirtualKeyboard::with_emitter(MockEmitter::default());
        let mut tablet = VirtualTablet::with_emitter(MockTabletEmitter::default(), OutputGeometry::default());

        // Rotate a full 2*PI radians in 8 steps of ~785 mrad each -> stays on circle, never lifts
        for _ in 0..8 {
            kb.handle_gesture_with_devices::<MockTabletEmitter, MockEmitter>(
                &gesture_pkt(GestureKind::Rotate, 0, 785, 0),
                Some(&mut tablet),
                None,
            )
            .unwrap();
        }
        // Only the initial PenDown batch should have BTN_TOUCH=1 (no edge lift/re-touch)
        let touch_downs = tablet
            .emitter
            .batches
            .iter()
            .filter(|b| b.contains(&InputEvent::new(EV_KEY, BTN_TOUCH, 1)))
            .count();
        assert_eq!(touch_downs, 1);
        assert!(kb.gesture_pos.0 >= 0.25 && kb.gesture_pos.0 <= 0.75);
        assert!(kb.gesture_pos.1 >= 0.25 && kb.gesture_pos.1 <= 0.75);

        kb.handle_gesture_with_devices::<MockTabletEmitter, MockEmitter>(
            &gesture_pkt(GestureKind::GestureEnd, 0, 0, 0),
            Some(&mut tablet),
            None,
        )
        .unwrap();
    }

    #[test]
    fn release_all_keys_clears_latched_modifiers_and_cursor_move_clears_active_gesture() {
        use super::super::tablet::OutputGeometry;

        let mut kb = VirtualKeyboard::with_emitter(MockEmitter::default());
        let mut tablet = VirtualTablet::with_emitter(MockTabletEmitter::default(), OutputGeometry::default());
        let mut mouse = VirtualMouse::with_emitter(MockEmitter::default());

        // Latch Ctrl + Space via Express Keys + start a Zoom gesture
        kb.handle_named_chord(&["Alt".into()], "down").unwrap();
        kb.handle_gesture_with_devices(&gesture_pkt(GestureKind::Zoom, 0, 0, 20), Some(&mut tablet), Some(&mut mouse))
            .unwrap();
        assert!(kb.has_active_gesture());

        // CursorMove immediately releases active gesture Ctrl
        kb.handle_gesture_with_devices(&gesture_pkt(GestureKind::CursorMove, 0, 0, 0), Some(&mut tablet), Some(&mut mouse))
            .unwrap();
        assert!(!kb.has_active_gesture());
        assert!(kb.emitter.events.contains(&InputEvent::new(EV_KEY, KEY_LEFTCTRL, 0)));

        // Re-hold Shift + Space gesture, then call release_all_keys -> clears both held Alt and gesture Shift/Space
        kb.handle_gesture_with_devices(&gesture_pkt(GestureKind::Rotate, 0, 50, 0), Some(&mut tablet), Some(&mut mouse))
            .unwrap();
        kb.emitter.events.clear();
        kb.release_all_with_devices(Some(&mut tablet), Some(&mut mouse)).unwrap();

        assert!(!kb.has_active_gesture());
        assert!(kb.held_keys.is_empty());
        assert!(kb.emitter.events.contains(&InputEvent::new(EV_KEY, KEY_LEFTALT, 0)));
        assert!(kb.emitter.events.contains(&InputEvent::new(EV_KEY, KEY_LEFTSHIFT, 0)));
        assert!(kb.emitter.events.contains(&InputEvent::new(EV_KEY, KEY_SPACE, 0)));
    }
}
