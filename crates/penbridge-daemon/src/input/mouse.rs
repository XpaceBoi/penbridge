//! Virtual pointer (absolute desktop cursor + relative mouse/scroll wheel) for universal gestures.

use std::io;

use super::tablet::{EventEmitter, OutputGeometry, ABS_COORD_MAX};
use super::uinput_sys::*;

const WHEEL_HI_RES_STEP: i32 = 120;

pub struct VirtualMouse<E: EventEmitter = UinputDevice> {
    pub(super) emitter: E,
    geometry: OutputGeometry,
    middle_down: bool,
    wheel_accum_x: i32,
    wheel_accum_y: i32,
}

impl VirtualMouse<UinputDevice> {
    pub fn create(geometry: OutputGeometry) -> io::Result<Self> {
        let dev = UinputDevice::open()?;
        dev.set_evbit(EV_KEY)?;
        dev.set_evbit(EV_ABS)?;
        dev.set_evbit(EV_REL)?;
        dev.set_evbit(EV_SYN)?;

        for key in [BTN_LEFT, BTN_RIGHT, BTN_MIDDLE] {
            dev.set_keybit(key)?;
        }
        dev.set_absbit(ABS_X)?;
        dev.set_absbit(ABS_Y)?;
        dev.setup_abs(ABS_X, 0, ABS_COORD_MAX, 200)?;
        dev.setup_abs(ABS_Y, 0, ABS_COORD_MAX, 200)?;

        for rel in [
            REL_X,
            REL_Y,
            REL_WHEEL,
            REL_HWHEEL,
            REL_WHEEL_HI_RES,
            REL_HWHEEL_HI_RES,
        ] {
            dev.set_relbit(rel)?;
        }

        // QEMU-tablet-style ID (no BTN_TOOL_PEN, no INPUT_PROP_DIRECT) so libinput/Wayland
        // moves the desktop `wl_pointer` directly to absolute coordinates across all apps.
        dev.create("PenBridge Virtual Pointer", 0x0627, 0x0001)?;
        Ok(Self::with_emitter_and_geometry(dev, geometry))
    }
}

impl<E: EventEmitter> VirtualMouse<E> {
    #[cfg(test)]
    pub fn with_emitter(emitter: E) -> Self {
        Self::with_emitter_and_geometry(emitter, OutputGeometry::default())
    }

    pub fn with_emitter_and_geometry(emitter: E, geometry: OutputGeometry) -> Self {
        Self {
            emitter,
            geometry,
            middle_down: false,
            wheel_accum_x: 0,
            wheel_accum_y: 0,
        }
    }

    pub fn move_abs(&mut self, x_norm: f32, y_norm: f32) -> io::Result<()> {
        let (ax, ay) = self.geometry.map_coords(x_norm, y_norm);
        self.emitter.emit(&[
            InputEvent::new(EV_ABS, ABS_X, ax),
            InputEvent::new(EV_ABS, ABS_Y, ay),
            InputEvent::syn(),
        ])
    }

    pub fn click_left(&mut self, x_norm: f32, y_norm: f32) -> io::Result<()> {
        self.move_abs(x_norm, y_norm)?;
        self.emitter.emit(&[
            InputEvent::new(EV_KEY, BTN_LEFT, 1),
            InputEvent::syn(),
            InputEvent::new(EV_KEY, BTN_LEFT, 0),
            InputEvent::syn(),
        ])
    }

    pub fn double_click_left(&mut self, x_norm: f32, y_norm: f32) -> io::Result<()> {
        self.move_abs(x_norm, y_norm)?;
        self.emitter.emit(&[
            InputEvent::new(EV_KEY, BTN_LEFT, 1),
            InputEvent::syn(),
            InputEvent::new(EV_KEY, BTN_LEFT, 0),
            InputEvent::syn(),
            InputEvent::new(EV_KEY, BTN_LEFT, 1),
            InputEvent::syn(),
            InputEvent::new(EV_KEY, BTN_LEFT, 0),
            InputEvent::syn(),
        ])
    }

    pub fn click_right(&mut self, x_norm: f32, y_norm: f32) -> io::Result<()> {
        self.move_abs(x_norm, y_norm)?;
        self.emitter.emit(&[
            InputEvent::new(EV_KEY, BTN_RIGHT, 1),
            InputEvent::syn(),
            InputEvent::new(EV_KEY, BTN_RIGHT, 0),
            InputEvent::syn(),
        ])
    }

    pub fn set_middle_button(&mut self, down: bool) -> io::Result<()> {
        if self.middle_down == down {
            return Ok(());
        }
        self.middle_down = down;
        self.emitter.emit(&[
            InputEvent::new(EV_KEY, BTN_MIDDLE, i32::from(down)),
            InputEvent::syn(),
        ])
    }

    pub fn move_rel(&mut self, dx: i32, dy: i32) -> io::Result<()> {
        let mut events = Vec::with_capacity(3);
        if dx != 0 {
            events.push(InputEvent::new(EV_REL, REL_X, dx));
        }
        if dy != 0 {
            events.push(InputEvent::new(EV_REL, REL_Y, dy));
        }
        if !events.is_empty() {
            events.push(InputEvent::syn());
            self.emitter.emit(&events)?;
        }
        Ok(())
    }

    pub fn scroll(&mut self, dx_hi_res: i32, dy_hi_res: i32) -> io::Result<()> {
        let mut events = Vec::with_capacity(5);
        if dx_hi_res != 0 {
            events.push(InputEvent::new(EV_REL, REL_HWHEEL_HI_RES, dx_hi_res));
            self.wheel_accum_x += dx_hi_res;
            let notches_x = self.wheel_accum_x / WHEEL_HI_RES_STEP;
            if notches_x != 0 {
                self.wheel_accum_x -= notches_x * WHEEL_HI_RES_STEP;
                events.push(InputEvent::new(EV_REL, REL_HWHEEL, notches_x));
            }
        }
        if dy_hi_res != 0 {
            events.push(InputEvent::new(EV_REL, REL_WHEEL_HI_RES, dy_hi_res));
            self.wheel_accum_y += dy_hi_res;
            let notches_y = self.wheel_accum_y / WHEEL_HI_RES_STEP;
            if notches_y != 0 {
                self.wheel_accum_y -= notches_y * WHEEL_HI_RES_STEP;
                events.push(InputEvent::new(EV_REL, REL_WHEEL, notches_y));
            }
        }
        if !events.is_empty() {
            events.push(InputEvent::syn());
            self.emitter.emit(&events)?;
        }
        Ok(())
    }

    pub fn release_all(&mut self) -> io::Result<()> {
        self.wheel_accum_x = 0;
        self.wheel_accum_y = 0;
        self.set_middle_button(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn accumulates_hi_res_scroll_into_discrete_wheel_notches() {
        let mut mouse = VirtualMouse::with_emitter(MockEmitter::default());
        mouse.scroll(0, 70).unwrap();
        assert!(!mouse.emitter.events.iter().any(|e| e.code == REL_WHEEL));

        mouse.scroll(0, 60).unwrap();
        assert!(mouse.emitter.events.contains(&InputEvent::new(EV_REL, REL_WHEEL, 1)));
    }

    #[test]
    fn middle_drag_and_release_emits_clean_sequence() {
        let mut mouse = VirtualMouse::with_emitter(MockEmitter::default());
        mouse.set_middle_button(true).unwrap();
        mouse.move_rel(12, -8).unwrap();
        mouse.release_all().unwrap();

        assert!(mouse.emitter.events.contains(&InputEvent::new(EV_KEY, BTN_MIDDLE, 1)));
        assert!(mouse.emitter.events.contains(&InputEvent::new(EV_REL, REL_X, 12)));
        assert!(mouse.emitter.events.contains(&InputEvent::new(EV_REL, REL_Y, -8)));
        assert!(mouse.emitter.events.contains(&InputEvent::new(EV_KEY, BTN_MIDDLE, 0)));
    }

    #[test]
    fn absolute_pointer_moves_and_clicks_map_output_geometry() {
        let geo = OutputGeometry {
            total_width: 3968.0,
            total_height: 1536.0,
            output_x: 1920.0,
            output_y: 0.0,
            output_width: 2048.0,
            output_height: 1536.0,
        };
        let mut mouse = VirtualMouse::with_emitter_and_geometry(MockEmitter::default(), geo);

        mouse.click_left(0.0, 0.5).unwrap();
        let abs_x = mouse.emitter.events.iter().find(|e| e.type_ == EV_ABS && e.code == ABS_X).unwrap().value;
        assert!((abs_x - 31710).abs() <= 2);
        assert!(mouse.emitter.events.contains(&InputEvent::new(EV_KEY, BTN_LEFT, 1)));
        assert!(mouse.emitter.events.contains(&InputEvent::new(EV_KEY, BTN_LEFT, 0)));

        mouse.emitter.events.clear();
        mouse.double_click_left(0.5, 0.5).unwrap();
        let left_downs = mouse.emitter.events.iter().filter(|e| **e == InputEvent::new(EV_KEY, BTN_LEFT, 1)).count();
        assert_eq!(left_downs, 2);

        mouse.emitter.events.clear();
        mouse.click_right(0.5, 0.5).unwrap();
        assert!(mouse.emitter.events.contains(&InputEvent::new(EV_KEY, BTN_RIGHT, 1)));
        assert!(mouse.emitter.events.contains(&InputEvent::new(EV_KEY, BTN_RIGHT, 0)));
    }
}
