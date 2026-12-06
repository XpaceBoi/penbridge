//! Virtual Wacom-style stylus tablet backed by `/dev/uinput`.

use std::io;

use penbridge_proto::{InputKind, PenPacket, PenTool};

use super::uinput_sys::*;

pub const ABS_COORD_MAX: i32 = 65535;
pub const ABS_PRESSURE_MAX: i32 = 4095;
pub const ABS_DISTANCE: u16 = 0x19;
pub const ABS_DISTANCE_MAX: i32 = 63;
pub const ABS_HOVER_DISTANCE: i32 = 16;
pub const ABS_TILT_MIN: i32 = -90;
pub const ABS_TILT_MAX: i32 = 90;

/// Abstracts `uinput` event writing so tablet state logic can be tested without `/dev/uinput`.
pub trait EventEmitter: Send {
    fn emit(&mut self, events: &[InputEvent]) -> io::Result<()>;
}

impl EventEmitter for UinputDevice {
    fn emit(&mut self, events: &[InputEvent]) -> io::Result<()> {
        UinputDevice::emit(self, events)
    }
}

/// Output rectangle inside the Wayland compositor layout.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutputGeometry {
    pub total_width: f32,
    pub total_height: f32,
    pub output_x: f32,
    pub output_y: f32,
    pub output_width: f32,
    pub output_height: f32,
}

impl Default for OutputGeometry {
    fn default() -> Self {
        Self {
            total_width: 1920.0,
            total_height: 1080.0,
            output_x: 0.0,
            output_y: 0.0,
            output_width: 1920.0,
            output_height: 1080.0,
        }
    }
}

impl OutputGeometry {
    /// Projects normalized `[0, 1]` iPad coordinates into global `ABS_X`/`ABS_Y` `[0, 65535]`.
    pub fn map_coords(&self, x_norm: f32, y_norm: f32) -> (i32, i32) {
        let xn = x_norm.clamp(0.0, 1.0);
        let yn = y_norm.clamp(0.0, 1.0);
        let tw = self.total_width.max(1.0);
        let th = self.total_height.max(1.0);

        let gx = ((self.output_x + xn * self.output_width) / tw).clamp(0.0, 1.0);
        let gy = ((self.output_y + yn * self.output_height) / th).clamp(0.0, 1.0);

        (
            (gx * ABS_COORD_MAX as f32).round() as i32,
            (gy * ABS_COORD_MAX as f32).round() as i32,
        )
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PressureCurve {
    pub gamma: f32,
    pub deadzone: f32,
}

impl Default for PressureCurve {
    fn default() -> Self {
        Self {
            gamma: 1.0,
            deadzone: 0.02,
        }
    }
}

impl PressureCurve {
    pub fn apply(&self, raw: f32) -> i32 {
        let clamped = raw.clamp(0.0, 1.0);
        if clamped <= self.deadzone {
            return 0;
        }
        let rescaled = (clamped - self.deadzone) / (1.0 - self.deadzone).max(0.001);
        let curved = rescaled.powf(self.gamma.clamp(0.2, 3.0));
        (curved * ABS_PRESSURE_MAX as f32).round() as i32
    }
}

pub struct VirtualTablet<E: EventEmitter = UinputDevice> {
    pub(super) emitter: E,
    geometry: OutputGeometry,
    curve: PressureCurve,
    active_tool: Option<PenTool>,
    touch_down: bool,
    stylus1: bool,
    stylus2: bool,
}

impl VirtualTablet<UinputDevice> {
    pub fn create(geometry: OutputGeometry) -> io::Result<Self> {
        let dev = UinputDevice::open()?;
        dev.set_evbit(EV_KEY)?;
        dev.set_evbit(EV_ABS)?;
        dev.set_evbit(EV_SYN)?;
        dev.set_propbit(INPUT_PROP_DIRECT)?;

        for key in [
            BTN_TOOL_PEN,
            BTN_TOOL_RUBBER,
            BTN_TOUCH,
            BTN_STYLUS,
            BTN_STYLUS2,
        ] {
            dev.set_keybit(key)?;
        }

        dev.set_absbit(ABS_X)?;
        dev.set_absbit(ABS_Y)?;
        dev.set_absbit(ABS_PRESSURE)?;
        dev.set_absbit(ABS_DISTANCE)?;
        dev.set_absbit(ABS_TILT_X)?;
        dev.set_absbit(ABS_TILT_Y)?;

        // Resolution in units/mm helps Wayland/libinput treat the virtual pen cleanly.
        dev.setup_abs(ABS_X, 0, ABS_COORD_MAX, 200)?;
        dev.setup_abs(ABS_Y, 0, ABS_COORD_MAX, 200)?;
        dev.setup_abs(ABS_PRESSURE, 0, ABS_PRESSURE_MAX, 0)?;
        dev.setup_abs(ABS_DISTANCE, 0, ABS_DISTANCE_MAX, 0)?;
        dev.setup_abs(ABS_TILT_X, ABS_TILT_MIN, ABS_TILT_MAX, 57)?;
        dev.setup_abs(ABS_TILT_Y, ABS_TILT_MIN, ABS_TILT_MAX, 57)?;

        // Vendor 0x056a (Wacom-compatible ID range for app tool detection), product 0x5042 ("PB")
        dev.create("PenBridge Virtual Stylus", 0x056a, 0x5042)?;

        Ok(Self::with_emitter(dev, geometry))
    }
}

impl<E: EventEmitter> VirtualTablet<E> {
    pub fn with_emitter(emitter: E, geometry: OutputGeometry) -> Self {
        Self {
            emitter,
            geometry,
            curve: PressureCurve::default(),
            active_tool: None,
            touch_down: false,
            stylus1: false,
            stylus2: false,
        }
    }

    #[allow(dead_code)]
    pub fn set_geometry(&mut self, geometry: OutputGeometry) {
        self.geometry = geometry;
    }

    pub fn set_pressure_curve(&mut self, gamma: f32, deadzone: f32) {
        self.curve = PressureCurve {
            gamma: gamma.clamp(0.2, 3.0),
            deadzone: deadzone.clamp(0.0, 0.4),
        };
    }

    pub fn handle_packet(&mut self, pkt: &PenPacket) -> io::Result<()> {
        let mut events = Vec::with_capacity(12);

        let (ax, ay) = self.geometry.map_coords(pkt.x_norm, pkt.y_norm);
        let tilt_x = (pkt.tilt_x as i32).clamp(ABS_TILT_MIN, ABS_TILT_MAX);
        let tilt_y = (pkt.tilt_y as i32).clamp(ABS_TILT_MIN, ABS_TILT_MAX);

        match pkt.kind {
            InputKind::PenDown | InputKind::PenMove | InputKind::PenHover => {
                // Ensure correct proximity tool bit is active
                let entering_proximity = self.active_tool != Some(pkt.tool);
                if entering_proximity {
                    if let Some(prev) = self.active_tool {
                        events.push(InputEvent::new(EV_KEY, tool_code(prev), 0));
                    }
                    events.push(InputEvent::new(EV_KEY, tool_code(pkt.tool), 1));
                    self.active_tool = Some(pkt.tool);
                }

                let is_touch = pkt.kind != InputKind::PenHover
                    && (pkt.kind == InputKind::PenDown || pkt.pressure > 0.0 || (pkt.buttons & 1) != 0);
                let pressure = if is_touch {
                    self.curve.apply(pkt.pressure).max(1)
                } else {
                    0
                };
                let distance = if is_touch { 0 } else { ABS_HOVER_DISTANCE };

                events.push(InputEvent::new(EV_ABS, ABS_X, ax));
                events.push(InputEvent::new(EV_ABS, ABS_Y, ay));
                events.push(InputEvent::new(EV_ABS, ABS_PRESSURE, pressure));
                events.push(InputEvent::new(EV_ABS, ABS_DISTANCE, distance));
                events.push(InputEvent::new(EV_ABS, ABS_TILT_X, tilt_x));
                events.push(InputEvent::new(EV_ABS, ABS_TILT_Y, tilt_y));

                if is_touch != self.touch_down || (entering_proximity && !is_touch) {
                    events.push(InputEvent::new(EV_KEY, BTN_TOUCH, i32::from(is_touch)));
                    self.touch_down = is_touch;
                }

                let b1 = (pkt.buttons & 0b010) != 0;
                let b2 = (pkt.buttons & 0b100) != 0;
                if b1 != self.stylus1 {
                    events.push(InputEvent::new(EV_KEY, BTN_STYLUS, i32::from(b1)));
                    self.stylus1 = b1;
                }
                if b2 != self.stylus2 {
                    events.push(InputEvent::new(EV_KEY, BTN_STYLUS2, i32::from(b2)));
                    self.stylus2 = b2;
                }
            }
            InputKind::PenUp => {
                events.push(InputEvent::new(EV_ABS, ABS_X, ax));
                events.push(InputEvent::new(EV_ABS, ABS_Y, ay));
                events.push(InputEvent::new(EV_ABS, ABS_PRESSURE, 0));
                events.push(InputEvent::new(EV_ABS, ABS_DISTANCE, ABS_HOVER_DISTANCE));
                if self.touch_down {
                    events.push(InputEvent::new(EV_KEY, BTN_TOUCH, 0));
                    self.touch_down = false;
                }
                if self.stylus1 {
                    events.push(InputEvent::new(EV_KEY, BTN_STYLUS, 0));
                    self.stylus1 = false;
                }
                if self.stylus2 {
                    events.push(InputEvent::new(EV_KEY, BTN_STYLUS2, 0));
                    self.stylus2 = false;
                }
                // flags & 1 keeps the tool in proximity (hovering) after lifting the tip.
                if (pkt.flags & 1) == 0 {
                    if let Some(prev) = self.active_tool.take() {
                        events.push(InputEvent::new(EV_KEY, tool_code(prev), 0));
                    }
                }
            }
            InputKind::KeyChord | InputKind::GestureAction => return Ok(()),
        }

        if !events.is_empty() {
            events.push(InputEvent::syn());
            self.emitter.emit(&events)?;
        }
        Ok(())
    }

    pub fn release_all(&mut self) -> io::Result<()> {
        let mut events = Vec::with_capacity(6);
        events.push(InputEvent::new(EV_ABS, ABS_PRESSURE, 0));
        events.push(InputEvent::new(EV_ABS, ABS_DISTANCE, ABS_HOVER_DISTANCE));
        if self.touch_down {
            events.push(InputEvent::new(EV_KEY, BTN_TOUCH, 0));
            self.touch_down = false;
        }
        if self.stylus1 {
            events.push(InputEvent::new(EV_KEY, BTN_STYLUS, 0));
            self.stylus1 = false;
        }
        if self.stylus2 {
            events.push(InputEvent::new(EV_KEY, BTN_STYLUS2, 0));
            self.stylus2 = false;
        }
        if let Some(prev) = self.active_tool.take() {
            events.push(InputEvent::new(EV_KEY, tool_code(prev), 0));
        }
        events.push(InputEvent::syn());
        self.emitter.emit(&events)
    }
}

fn tool_code(tool: PenTool) -> u16 {
    match tool {
        PenTool::Pen => BTN_TOOL_PEN,
        PenTool::Eraser => BTN_TOOL_RUBBER,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct MockEmitter {
        batches: Vec<Vec<InputEvent>>,
    }

    impl EventEmitter for MockEmitter {
        fn emit(&mut self, events: &[InputEvent]) -> io::Result<()> {
            self.batches.push(events.to_vec());
            Ok(())
        }
    }

    #[test]
    fn maps_extended_right_output_coordinates() {
        // Laptop 1920x1080 at (0,0) + iPad virtual 2048x1536 at (1920, 0)
        let geo = OutputGeometry {
            total_width: 3968.0,
            total_height: 1536.0,
            output_x: 1920.0,
            output_y: 0.0,
            output_width: 2048.0,
            output_height: 1536.0,
        };
        let (x0, y0) = geo.map_coords(0.0, 0.0);
        let (x1, y1) = geo.map_coords(1.0, 1.0);
        // x0 should start near 1920/3968 * 65535 ~= 31710
        assert!((x0 - 31710).abs() <= 2, "x0 was {x0}");
        assert_eq!(y0, 0);
        assert_eq!(x1, ABS_COORD_MAX);
        assert_eq!(y1, ABS_COORD_MAX);
    }

    #[test]
    fn pressure_curve_respects_deadzone_and_gamma() {
        let curve = PressureCurve {
            gamma: 2.0,
            deadzone: 0.1,
        };
        assert_eq!(curve.apply(0.05), 0);
        assert_eq!(curve.apply(1.0), ABS_PRESSURE_MAX);
        let mid = curve.apply(0.55); // rescaled = 0.5 -> 0.25 * 4095 ~= 1024
        assert!((mid - 1024).abs() <= 2, "mid was {mid}");
    }

    #[test]
    fn pen_stroke_lifecycle_emits_expected_evdev_sequence() {
        let mut tablet = VirtualTablet::with_emitter(MockEmitter::default(), OutputGeometry::default());
        tablet
            .handle_packet(&PenPacket {
                kind: InputKind::PenDown,
                tool: PenTool::Pen,
                buttons: 1,
                flags: 0,
                x_norm: 0.5,
                y_norm: 0.5,
                pressure: 0.5,
                tilt_x: -12,
                tilt_y: 20,
                seq: 1,
            })
            .unwrap();

        tablet
            .handle_packet(&PenPacket {
                kind: InputKind::PenUp,
                tool: PenTool::Pen,
                buttons: 0,
                flags: 0,
                x_norm: 0.5,
                y_norm: 0.5,
                pressure: 0.0,
                tilt_x: 0,
                tilt_y: 0,
                seq: 2,
            })
            .unwrap();

        assert_eq!(tablet.emitter.batches.len(), 2);
        let down = &tablet.emitter.batches[0];
        assert!(down.contains(&InputEvent::new(EV_KEY, BTN_TOOL_PEN, 1)));
        assert!(down.contains(&InputEvent::new(EV_KEY, BTN_TOUCH, 1)));
        assert!(down.contains(&InputEvent::new(EV_ABS, ABS_TILT_X, -12)));
        assert!(down.contains(&InputEvent::new(EV_ABS, ABS_TILT_Y, 20)));
        assert_eq!(down.last(), Some(&InputEvent::syn()));

        let up = &tablet.emitter.batches[1];
        assert!(up.contains(&InputEvent::new(EV_ABS, ABS_PRESSURE, 0)));
        assert!(up.contains(&InputEvent::new(EV_KEY, BTN_TOUCH, 0)));
        assert!(up.contains(&InputEvent::new(EV_KEY, BTN_TOOL_PEN, 0)));
        assert_eq!(up.last(), Some(&InputEvent::syn()));
    }

    #[test]
    fn pen_hover_asserts_tool_pen_without_touch_and_survives_pen_up() {
        let mut tablet = VirtualTablet::with_emitter(MockEmitter::default(), OutputGeometry::default());

        // 1. Initial hover before any touch
        tablet
            .handle_packet(&PenPacket {
                kind: InputKind::PenHover,
                tool: PenTool::Pen,
                buttons: 0,
                flags: 0,
                x_norm: 0.25,
                y_norm: 0.75,
                pressure: 0.0,
                tilt_x: 5,
                tilt_y: -5,
                seq: 1,
            })
            .unwrap();

        let first_hover = &tablet.emitter.batches[0];
        assert!(first_hover.contains(&InputEvent::new(EV_KEY, BTN_TOOL_PEN, 1)));
        assert!(first_hover.contains(&InputEvent::new(EV_KEY, BTN_TOUCH, 0)));
        assert!(first_hover.contains(&InputEvent::new(EV_ABS, ABS_PRESSURE, 0)));
        assert!(first_hover.contains(&InputEvent::new(EV_ABS, ABS_DISTANCE, ABS_HOVER_DISTANCE)));
        assert!(!first_hover.contains(&InputEvent::new(EV_KEY, BTN_TOUCH, 1)));

        // 2. Touch down -> release -> hover again re-asserts BTN_TOOL_PEN=1 and BTN_TOUCH=0
        tablet
            .handle_packet(&PenPacket {
                kind: InputKind::PenDown,
                tool: PenTool::Pen,
                buttons: 1,
                flags: 0,
                x_norm: 0.5,
                y_norm: 0.5,
                pressure: 0.5,
                tilt_x: 0,
                tilt_y: 0,
                seq: 2,
            })
            .unwrap();
        let down = &tablet.emitter.batches[1];
        assert!(down.contains(&InputEvent::new(EV_KEY, BTN_TOUCH, 1)));
        assert!(down.contains(&InputEvent::new(EV_ABS, ABS_DISTANCE, 0)));

        tablet
            .handle_packet(&PenPacket {
                kind: InputKind::PenUp,
                tool: PenTool::Pen,
                buttons: 0,
                flags: 0,
                x_norm: 0.5,
                y_norm: 0.5,
                pressure: 0.0,
                tilt_x: 0,
                tilt_y: 0,
                seq: 3,
            })
            .unwrap();

        tablet
            .handle_packet(&PenPacket {
                kind: InputKind::PenHover,
                tool: PenTool::Pen,
                buttons: 0,
                flags: 0,
                x_norm: 0.6,
                y_norm: 0.4,
                pressure: 0.0,
                tilt_x: 0,
                tilt_y: 0,
                seq: 4,
            })
            .unwrap();

        let rehover = &tablet.emitter.batches[3];
        assert!(rehover.contains(&InputEvent::new(EV_KEY, BTN_TOOL_PEN, 1)));
        assert!(rehover.contains(&InputEvent::new(EV_KEY, BTN_TOUCH, 0)));
        assert!(rehover.contains(&InputEvent::new(EV_ABS, ABS_PRESSURE, 0)));
        assert!(rehover.contains(&InputEvent::new(EV_ABS, ABS_DISTANCE, ABS_HOVER_DISTANCE)));
    }

    #[test]
    fn pen_down_to_hover_or_hover_flag_up_keeps_tool_pen_active() {
        let mut tablet = VirtualTablet::with_emitter(MockEmitter::default(), OutputGeometry::default());

        tablet
            .handle_packet(&PenPacket {
                kind: InputKind::PenDown,
                tool: PenTool::Pen,
                buttons: 1,
                flags: 0,
                x_norm: 0.3,
                y_norm: 0.3,
                pressure: 0.6,
                tilt_x: 0,
                tilt_y: 0,
                seq: 1,
            })
            .unwrap();

        // Direct transition PenDown -> PenHover drops touch without dropping BTN_TOOL_PEN
        tablet
            .handle_packet(&PenPacket {
                kind: InputKind::PenHover,
                tool: PenTool::Pen,
                buttons: 1, // ignored for PenHover
                flags: 0,
                x_norm: 0.4,
                y_norm: 0.4,
                pressure: 0.6, // ignored for PenHover
                tilt_x: 0,
                tilt_y: 0,
                seq: 2,
            })
            .unwrap();

        let hover = &tablet.emitter.batches[1];
        assert!(hover.contains(&InputEvent::new(EV_KEY, BTN_TOUCH, 0)));
        assert!(hover.contains(&InputEvent::new(EV_ABS, ABS_PRESSURE, 0)));
        assert!(!hover.contains(&InputEvent::new(EV_KEY, BTN_TOOL_PEN, 0)));

        // PenUp with flags=1 (stay in hover proximity) keeps BTN_TOOL_PEN=1
        tablet
            .handle_packet(&PenPacket {
                kind: InputKind::PenUp,
                tool: PenTool::Pen,
                buttons: 0,
                flags: 1,
                x_norm: 0.4,
                y_norm: 0.4,
                pressure: 0.0,
                tilt_x: 0,
                tilt_y: 0,
                seq: 3,
            })
            .unwrap();

        let stay_hover_up = &tablet.emitter.batches[2];
        assert!(!stay_hover_up.contains(&InputEvent::new(EV_KEY, BTN_TOOL_PEN, 0)));
    }

    #[test]
    fn release_all_drops_active_stylus_touch_buttons_and_tool() {
        let mut tablet = VirtualTablet::with_emitter(MockEmitter::default(), OutputGeometry::default());
        tablet
            .handle_packet(&PenPacket {
                kind: InputKind::PenDown,
                tool: PenTool::Pen,
                buttons: 0b111,
                flags: 0,
                x_norm: 0.5,
                y_norm: 0.5,
                pressure: 0.7,
                tilt_x: 0,
                tilt_y: 0,
                seq: 1,
            })
            .unwrap();

        tablet.release_all().unwrap();
        let released = tablet.emitter.batches.last().unwrap();
        assert!(released.contains(&InputEvent::new(EV_ABS, ABS_PRESSURE, 0)));
        assert!(released.contains(&InputEvent::new(EV_KEY, BTN_TOUCH, 0)));
        assert!(released.contains(&InputEvent::new(EV_KEY, BTN_STYLUS, 0)));
        assert!(released.contains(&InputEvent::new(EV_KEY, BTN_STYLUS2, 0)));
        assert!(released.contains(&InputEvent::new(EV_KEY, BTN_TOOL_PEN, 0)));
    }
}
