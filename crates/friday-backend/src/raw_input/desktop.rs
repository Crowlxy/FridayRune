use friday_core::placement::DesktopDoubleClick;
use std::ffi::c_void;
use std::ptr;

const SM_SWAPBUTTON: i32 = 23;
const SM_CXDOUBLECLK: i32 = 36;
const SM_CYDOUBLECLK: i32 = 37;
const PRIMARY_BUTTON_DOWNS: u16 = 0x0005;
const UIA_LIST_ITEM_CONTROL_TYPE: i32 = 50007;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Press {
    pub point: Point,
    pub at: i64,
    pub interval: i64,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetTickCount64() -> u64;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetMessagePos() -> u32;
    fn GetMessageTime() -> i32;
    fn GetDoubleClickTime() -> u32;
    fn GetSystemMetrics(index: i32) -> i32;
    fn GetSystemMetricsForDpi(index: i32, dpi: u32) -> i32;
    fn GetForegroundWindow() -> isize;
    fn WindowFromPoint(point: Point) -> isize;
    fn GetParent(hwnd: isize) -> isize;
    fn GetClassNameW(hwnd: isize, name: *mut u16, capacity: i32) -> i32;
}

pub(super) fn is_any_button_down(flags: u16) -> bool {
    const BUTTON_DOWNS: u16 = 0x0155;
    flags & BUTTON_DOWNS != 0
}

pub(super) fn is_button_down(flags: u16) -> bool {
    flags & PRIMARY_BUTTON_DOWNS != 0
}

pub(super) fn detect(
    detector: &mut DesktopDoubleClick,
    flags: u16,
    swapped: impl FnOnce() -> bool,
    probe: impl FnOnce() -> Option<(Press, [i32; 2])>,
    foreground: impl FnOnce() -> bool,
) -> Option<Press> {
    if !is_button_down(flags) {
        return None;
    }
    let primary = if swapped() { 0x0004 } else { 0x0001 };
    if flags & primary == 0 {
        detector.reset();
        return None;
    }
    let Some((press, distance)) = probe() else {
        detector.reset();
        return None;
    };
    (detector.press_with_tolerance(
        press.at,
        press.point.x,
        press.point.y,
        press.interval,
        distance,
    ) && foreground())
    .then_some(press)
}

pub(super) fn swapped_buttons() -> bool {
    // SAFETY: Read-only query for the system mouse button preference.
    unsafe { GetSystemMetrics(SM_SWAPBUTTON) != 0 }
}

pub(super) fn tick() -> u64 {
    // SAFETY: Reads the monotonic Windows uptime without using any pointers.
    unsafe { GetTickCount64() }
}

pub(super) fn message_point(position: u32) -> Point {
    Point {
        x: i32::from(position as i16),
        y: i32::from((position >> 16) as i16),
    }
}

pub(super) fn message_tick(now: u64, message_time: u32) -> i64 {
    now as i64 - i64::from((now as u32).wrapping_sub(message_time))
}

pub(super) fn probe_press() -> Option<(Press, [i32; 2])> {
    // SAFETY: The Raw Input thread is processing its retrieved message. The APIs only read its
    // position and timestamp and the current OS double-click settings.
    unsafe {
        let point = message_point(GetMessagePos());
        let message_time = GetMessageTime() as u32;
        if !is_desktop_list_at(point) {
            return None;
        }
        let at = message_tick(tick(), message_time);
        let interval = i64::from(GetDoubleClickTime());
        let dpi = crate::win32::dpi_at_point(point.x, point.y);
        let minimum = (8 * dpi).div_ceil(96) as i32;
        let distance = [SM_CXDOUBLECLK, SM_CYDOUBLECLK]
            .map(|axis| GetSystemMetricsForDpi(axis, dpi).max(minimum));
        Some((
            Press {
                point,
                at,
                interval,
            },
            distance,
        ))
    }
}

fn class_is(hwnd: isize, names: &[&str]) -> bool {
    let mut class = [0; 32];
    // SAFETY: The class buffer is writable and sized for the capacity passed to Win32.
    let length = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
    length > 0
        && names.iter().any(|name| {
            class[..length as usize]
                .iter()
                .copied()
                .eq(name.encode_utf16())
        })
}

fn is_desktop_host(hwnd: isize) -> bool {
    class_is(hwnd, &["Progman", "WorkerW"])
}

pub(super) fn is_desktop_foreground() -> bool {
    // SAFETY: The returned HWND is only used for a read-only class query.
    is_desktop_host(unsafe { GetForegroundWindow() })
}

pub(super) fn is_desktop_list_at(point: Point) -> bool {
    // SAFETY: These APIs only query the existing HWND hierarchy and accept absent windows.
    unsafe {
        let list = WindowFromPoint(point);
        if !class_is(list, &["SysListView32"]) {
            return false;
        }
        let view = GetParent(list);
        class_is(view, &["SHELLDLL_DefView"]) && is_desktop_host(GetParent(view))
    }
}

impl Press {
    pub(super) fn is_fresh(self, now: u64) -> bool {
        (0..=self.interval).contains(&(now as i64 - self.at))
    }

    pub(super) fn is_confirmation_fresh(self, now: u64) -> bool {
        // UI Automation can take longer than the click interval on its first query.
        (0..=self.interval.max(1500)).contains(&(now as i64 - self.at))
    }

    pub(super) fn is_confirmed(
        self,
        control_type: Option<i32>,
        now: u64,
        foreground: impl FnOnce() -> bool,
        at_desktop_list: impl FnOnce(Point) -> bool,
    ) -> bool {
        // Explorer exposes icons as ListItem. A failed UIA query cannot certify empty space.
        control_type.is_some_and(|kind| kind != UIA_LIST_ITEM_CONTROL_TYPE)
            && self.is_confirmation_fresh(now)
            && foreground()
            && at_desktop_list(self.point)
    }
}

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, flags: u32) -> i32;
    fn CoUninitialize();
    fn CoCreateInstance(
        class: *const Guid,
        outer: *mut c_void,
        context: u32,
        interface: *const Guid,
        result: *mut *mut c_void,
    ) -> i32;
}

struct ComApartment;

impl Drop for ComApartment {
    fn drop(&mut self) {
        // SAFETY: The successful CoInitializeEx call was made on this same thread.
        unsafe { CoUninitialize() };
    }
}

struct ComObject(*mut c_void);

impl ComObject {
    fn obtain(create: impl FnOnce(*mut *mut c_void) -> i32) -> Option<Self> {
        let mut result = ptr::null_mut();
        let status = create(&mut result);
        (status >= 0 && !result.is_null()).then(|| Self(result))
    }

    // SAFETY: The caller must choose a slot on the object's COM interface.
    unsafe fn slot(&self, index: usize) -> usize {
        // SAFETY: An owned, non-null COM interface starts with its vtable pointer.
        unsafe { *(*self.0.cast::<*const usize>()).add(index) }
    }
}

impl Drop for ComObject {
    fn drop(&mut self) {
        // SAFETY: Slot 2 is IUnknown::Release for both UI Automation interfaces.
        unsafe {
            let release: unsafe extern "system" fn(*mut c_void) -> u32 =
                std::mem::transmute(self.slot(2));
            release(self.0);
        }
    }
}

pub(super) fn control_type_at(point: Point) -> Option<i32> {
    const CLSID_CUI_AUTOMATION: Guid = Guid(
        0xff48dba4,
        0x60ef,
        0x4201,
        0xaa8754103eef594e_u64.to_be_bytes(),
    );
    const IID_IUI_AUTOMATION: Guid = Guid(
        0x30cbe57d,
        0xd9d0,
        0x452a,
        0xab137ac5ac4825ee_u64.to_be_bytes(),
    );
    const COINIT_MULTITHREADED: u32 = 0;
    const CLSCTX_INPROC_SERVER: u32 = 1;
    // SAFETY: Initializes COM MTA on the background callback thread for this query.
    if unsafe { CoInitializeEx(ptr::null_mut(), COINIT_MULTITHREADED) } < 0 {
        return None;
    }
    let _apartment = ComApartment;
    // SAFETY: The GUIDs request IUIAutomation and result is a writable out pointer.
    let automation = ComObject::obtain(|result| unsafe {
        CoCreateInstance(
            &CLSID_CUI_AUTOMATION,
            ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_IUI_AUTOMATION,
            result,
        )
    })?;
    // SAFETY: IUIAutomation slot 7 is ElementFromPoint. It returns an owned IUIAutomationElement.
    let element = ComObject::obtain(|result| unsafe {
        let from_point: unsafe extern "system" fn(*mut c_void, Point, *mut *mut c_void) -> i32 =
            std::mem::transmute(automation.slot(7));
        from_point(automation.0, point, result)
    })?;
    // SAFETY: IUIAutomationElement slot 21 is get_CurrentControlType with an i32 out parameter.
    unsafe {
        let control_type: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 =
            std::mem::transmute(element.slot(21));
        let mut kind = 0;
        (control_type(element.0, &mut kind) >= 0).then_some(kind)
    }
}
