//! DWM owns the live previews while the switcher is visible.

#[cfg(windows)]
mod native {
    use std::cell::RefCell;

    #[repr(C)]
    #[derive(Default)]
    struct Size {
        width: i32,
        height: i32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct Properties {
        flags: u32,
        destination: [i32; 4],
        source: [i32; 4],
        opacity: u8,
        visible: i32,
        source_client_only: i32,
    }

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmRegisterThumbnail(destination: isize, source: isize, result: *mut isize) -> i32;
        fn DwmQueryThumbnailSourceSize(thumbnail: isize, size: *mut Size) -> i32;
        fn DwmUpdateThumbnailProperties(thumbnail: isize, properties: *const Properties) -> i32;
        fn DwmUnregisterThumbnail(thumbnail: isize) -> i32;
    }

    struct Thumbnail(isize);

    impl Thumbnail {
        fn show(destination: isize, source: isize, rect: [f64; 4]) -> Option<Self> {
            let mut handle = 0;
            // SAFETY: DWM validates both HWNDs. The result pointer is writable.
            if unsafe { DwmRegisterThumbnail(destination, source, &mut handle) } < 0 || handle == 0
            {
                return None;
            }
            let thumbnail = Self(handle);
            let mut size = Size::default();
            // SAFETY: The thumbnail handle is owned by this object, and size is writable.
            if unsafe { DwmQueryThumbnailSourceSize(handle, &mut size) } < 0
                || size.width <= 0
                || size.height <= 0
            {
                return None;
            }
            let [left, top, box_width, box_height] = rect;
            let fit = (box_width / f64::from(size.width))
                .min(box_height / f64::from(size.height))
                .min(1.0);
            let w = f64::from(size.width) * fit;
            let h = f64::from(size.height) * fit;
            let x = left + (box_width - w) / 2.0;
            let y = top + (box_height - h) / 2.0;
            let round = |v: f64| v.round_ties_even() as i32;
            let properties = Properties {
                flags: 0x01 | 0x08,
                destination: [round(x), round(y), round(x + w), round(y + h)],
                visible: 1,
                ..Default::default()
            };
            // SAFETY: The valid DWM handle and initialized properties are borrowed for the call.
            (unsafe { DwmUpdateThumbnailProperties(handle, &properties) } >= 0).then_some(thumbnail)
        }
    }

    impl Drop for Thumbnail {
        fn drop(&mut self) {
            // SAFETY: This handle is released once, by its owner.
            unsafe { DwmUnregisterThumbnail(self.0) };
        }
    }

    #[derive(Default)]
    struct Page {
        destination: isize,
        slots: Vec<(isize, [f64; 4])>,
        active: Vec<(isize, Thumbnail)>,
    }

    thread_local! {
        static PAGE: RefCell<Page> = RefCell::new(Page::default());
    }

    pub fn show(destination: isize, slots: Vec<(isize, [f64; 4])>) -> Vec<isize> {
        PAGE.with(|page| {
            let mut page = page.borrow_mut();
            if page.destination != destination || page.slots != slots {
                page.active.clear();
                page.active = slots
                    .iter()
                    .filter_map(|&(hwnd, rect)| {
                        Thumbnail::show(destination, hwnd, rect).map(|handle| (hwnd, handle))
                    })
                    .collect();
                page.slots = slots;
                page.destination = destination;
            }
            page.active.iter().map(|(hwnd, _)| *hwnd).collect()
        })
    }

    pub fn clear() {
        PAGE.with(|page| *page.borrow_mut() = Page::default());
    }
}

#[cfg(windows)]
pub use native::{clear, show};

#[cfg(not(windows))]
pub fn clear() {}
