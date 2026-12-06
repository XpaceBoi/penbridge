//! Low-level Linux `/dev/uinput` and `evdev` constants/ioctl wrappers.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::io::AsRawFd;

pub const UINPUT_MAX_NAME_SIZE: usize = 80;

// Event types (<linux/input-event-codes.h>)
pub const EV_SYN: u16 = 0x00;
pub const EV_KEY: u16 = 0x01;
pub const EV_REL: u16 = 0x02;
pub const EV_ABS: u16 = 0x03;

pub const SYN_REPORT: u16 = 0x00;

// Relative axes
pub const REL_X: u16 = 0x00;
pub const REL_Y: u16 = 0x01;
pub const REL_HWHEEL: u16 = 0x06;
pub const REL_WHEEL: u16 = 0x08;
pub const REL_WHEEL_HI_RES: u16 = 0x0b;
pub const REL_HWHEEL_HI_RES: u16 = 0x0c;

// Mouse buttons
pub const BTN_LEFT: u16 = 0x110;
pub const BTN_RIGHT: u16 = 0x111;
pub const BTN_MIDDLE: u16 = 0x112;

// Absolute axes
pub const ABS_X: u16 = 0x00;
pub const ABS_Y: u16 = 0x01;
pub const ABS_PRESSURE: u16 = 0x18;
pub const ABS_TILT_X: u16 = 0x1a;
pub const ABS_TILT_Y: u16 = 0x1b;

// Stylus / tablet buttons
pub const BTN_TOOL_PEN: u16 = 0x140;
pub const BTN_TOOL_RUBBER: u16 = 0x141;
pub const BTN_TOUCH: u16 = 0x14a;
pub const BTN_STYLUS: u16 = 0x14b;
pub const BTN_STYLUS2: u16 = 0x14c;

// Device properties
pub const INPUT_PROP_DIRECT: u16 = 0x01;

// Bus type
pub const BUS_USB: u16 = 0x03;

// Keyboard keycodes (<linux/input-event-codes.h>)
pub const KEY_ESC: u16 = 1;
pub const KEY_1: u16 = 2;
pub const KEY_2: u16 = 3;
pub const KEY_3: u16 = 4;
pub const KEY_4: u16 = 5;
pub const KEY_5: u16 = 6;
pub const KEY_6: u16 = 7;
pub const KEY_7: u16 = 8;
pub const KEY_8: u16 = 9;
pub const KEY_9: u16 = 10;
pub const KEY_0: u16 = 11;
pub const KEY_MINUS: u16 = 12;
pub const KEY_EQUAL: u16 = 13;
pub const KEY_BACKSPACE: u16 = 14;
pub const KEY_TAB: u16 = 15;
pub const KEY_Q: u16 = 16;
pub const KEY_W: u16 = 17;
pub const KEY_E: u16 = 18;
pub const KEY_R: u16 = 19;
pub const KEY_T: u16 = 20;
pub const KEY_Y: u16 = 21;
pub const KEY_U: u16 = 22;
pub const KEY_I: u16 = 23;
pub const KEY_O: u16 = 24;
pub const KEY_P: u16 = 25;
pub const KEY_LEFTBRACE: u16 = 26;
pub const KEY_RIGHTBRACE: u16 = 27;
pub const KEY_ENTER: u16 = 28;
pub const KEY_LEFTCTRL: u16 = 29;
pub const KEY_A: u16 = 30;
pub const KEY_S: u16 = 31;
pub const KEY_D: u16 = 32;
pub const KEY_F: u16 = 33;
pub const KEY_G: u16 = 34;
pub const KEY_H: u16 = 35;
pub const KEY_J: u16 = 36;
pub const KEY_K: u16 = 37;
pub const KEY_L: u16 = 38;
pub const KEY_LEFTSHIFT: u16 = 42;
pub const KEY_Z: u16 = 44;
pub const KEY_X: u16 = 45;
pub const KEY_C: u16 = 46;
pub const KEY_V: u16 = 47;
pub const KEY_B: u16 = 48;
pub const KEY_N: u16 = 49;
pub const KEY_M: u16 = 50;
pub const KEY_COMMA: u16 = 51;
pub const KEY_DOT: u16 = 52;
pub const KEY_SLASH: u16 = 53;
pub const KEY_LEFTALT: u16 = 56;
pub const KEY_SPACE: u16 = 57;
pub const KEY_DELETE: u16 = 111;
pub const KEY_LEFTMETA: u16 = 125;

// Linux ioctl encoding (<asm-generic/ioctl.h>)
const IOC_NONE: libc::c_ulong = 0;
const IOC_WRITE: libc::c_ulong = 1;
const UINPUT_IOCTL_BASE: libc::c_ulong = b'U' as libc::c_ulong;

const fn ioc(dir: libc::c_ulong, ty: libc::c_ulong, nr: libc::c_ulong, size: usize) -> libc::c_ulong {
    (dir << 30) | ((size as libc::c_ulong) << 16) | (ty << 8) | nr
}

const fn uinput_io(nr: libc::c_ulong) -> libc::c_ulong {
    ioc(IOC_NONE, UINPUT_IOCTL_BASE, nr, 0)
}

const fn uinput_iow<T>(nr: libc::c_ulong) -> libc::c_ulong {
    ioc(IOC_WRITE, UINPUT_IOCTL_BASE, nr, std::mem::size_of::<T>())
}

pub const UI_DEV_CREATE: libc::c_ulong = uinput_io(1);
pub const UI_DEV_DESTROY: libc::c_ulong = uinput_io(2);
pub const UI_DEV_SETUP: libc::c_ulong = uinput_iow::<UinputSetup>(3);
pub const UI_ABS_SETUP: libc::c_ulong = uinput_iow::<UinputAbsSetup>(4);
pub const UI_SET_EVBIT: libc::c_ulong = uinput_iow::<libc::c_int>(100);
pub const UI_SET_KEYBIT: libc::c_ulong = uinput_iow::<libc::c_int>(101);
pub const UI_SET_RELBIT: libc::c_ulong = uinput_iow::<libc::c_int>(102);
pub const UI_SET_ABSBIT: libc::c_ulong = uinput_iow::<libc::c_int>(103);
pub const UI_SET_PROPBIT: libc::c_ulong = uinput_iow::<libc::c_int>(110);

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct InputId {
    pub bustype: u16,
    pub vendor: u16,
    pub product: u16,
    pub version: u16,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct InputAbsInfo {
    pub value: i32,
    pub minimum: i32,
    pub maximum: i32,
    pub fuzz: i32,
    pub flat: i32,
    pub resolution: i32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct UinputSetup {
    pub id: InputId,
    pub name: [u8; UINPUT_MAX_NAME_SIZE],
    pub ff_effects_max: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct UinputAbsSetup {
    pub code: u16,
    pub absinfo: InputAbsInfo,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct InputEvent {
    pub time: libc::timeval,
    pub type_: u16,
    pub code: u16,
    pub value: i32,
}

impl PartialEq for InputEvent {
    fn eq(&self, other: &Self) -> bool {
        self.time.tv_sec == other.time.tv_sec
            && self.time.tv_usec == other.time.tv_usec
            && self.type_ == other.type_
            && self.code == other.code
            && self.value == other.value
    }
}

impl Eq for InputEvent {}

impl InputEvent {
    pub fn new(type_: u16, code: u16, value: i32) -> Self {
        Self {
            time: libc::timeval {
                tv_sec: 0,
                tv_usec: 0,
            },
            type_,
            code,
            value,
        }
    }

    pub fn syn() -> Self {
        Self::new(EV_SYN, SYN_REPORT, 0)
    }
}

/// Thin safe wrapper around an open `/dev/uinput` virtual device file descriptor.
pub struct UinputDevice {
    file: File,
}

impl UinputDevice {
    pub fn open() -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/uinput")?;
        Ok(Self { file })
    }

    pub fn set_evbit(&self, ev: u16) -> io::Result<()> {
        self.ioctl_int(UI_SET_EVBIT, ev as libc::c_int)
    }

    pub fn set_keybit(&self, key: u16) -> io::Result<()> {
        self.ioctl_int(UI_SET_KEYBIT, key as libc::c_int)
    }

    pub fn set_relbit(&self, rel: u16) -> io::Result<()> {
        self.ioctl_int(UI_SET_RELBIT, rel as libc::c_int)
    }

    pub fn set_absbit(&self, abs: u16) -> io::Result<()> {
        self.ioctl_int(UI_SET_ABSBIT, abs as libc::c_int)
    }

    pub fn set_propbit(&self, prop: u16) -> io::Result<()> {
        self.ioctl_int(UI_SET_PROPBIT, prop as libc::c_int)
    }

    pub fn setup_abs(&self, code: u16, min: i32, max: i32, resolution: i32) -> io::Result<()> {
        let setup = UinputAbsSetup {
            code,
            absinfo: InputAbsInfo {
                value: 0,
                minimum: min,
                maximum: max,
                fuzz: 0,
                flat: 0,
                resolution,
            },
        };
        let rc = unsafe { libc::ioctl(self.file.as_raw_fd(), UI_ABS_SETUP as _, &setup) };
        if rc < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn create(&self, name: &str, vendor: u16, product: u16) -> io::Result<()> {
        let mut name_buf = [0u8; UINPUT_MAX_NAME_SIZE];
        let bytes = name.as_bytes();
        let copy_len = bytes.len().min(UINPUT_MAX_NAME_SIZE - 1);
        name_buf[..copy_len].copy_from_slice(&bytes[..copy_len]);

        let setup = UinputSetup {
            id: InputId {
                bustype: BUS_USB,
                vendor,
                product,
                version: 1,
            },
            name: name_buf,
            ff_effects_max: 0,
        };
        let rc = unsafe { libc::ioctl(self.file.as_raw_fd(), UI_DEV_SETUP as _, &setup) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        let rc = unsafe { libc::ioctl(self.file.as_raw_fd(), UI_DEV_CREATE as _) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn emit(&self, events: &[InputEvent]) -> io::Result<()> {
        use std::io::Write;
        let ptr = events.as_ptr() as *const u8;
        let len = std::mem::size_of_val(events);
        let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
        let mut f = &self.file;
        f.write_all(slice)
    }

    fn ioctl_int(&self, req: libc::c_ulong, val: libc::c_int) -> io::Result<()> {
        let rc = unsafe { libc::ioctl(self.file.as_raw_fd(), req as _, val) };
        if rc < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

impl Drop for UinputDevice {
    fn drop(&mut self) {
        unsafe {
            libc::ioctl(self.file.as_raw_fd(), UI_DEV_DESTROY as _);
        }
    }
}
