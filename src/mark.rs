use windows_sys::Win32::{
    Foundation::HWND,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        WindowsAndMessaging::{
            DestroyIcon, HICON, ICON_BIG, ICON_SMALL, IMAGE_ICON, LoadImageW, SM_CXICON,
            SM_CXSMICON, SendMessageW, WM_SETICON,
        },
    },
};

struct NativeIcon(HICON);

impl NativeIcon {
    fn load(size: i32) -> Option<Self> {
        // winresource::set_icon embeds the multi-resolution ICO as group 1.
        // Load its original 1-bit AND mask instead of rebuilding it from RGBA.
        let icon = unsafe {
            let module = GetModuleHandleW(std::ptr::null());
            if module.is_null() || size <= 0 {
                return None;
            }
            LoadImageW(
                module,
                std::ptr::without_provenance(1),
                IMAGE_ICON,
                size,
                size,
                0,
            )
        };
        (!icon.is_null()).then(|| Self(icon))
    }
}

impl Drop for NativeIcon {
    fn drop(&mut self) {
        // LoadImageW without LR_SHARED returns an owned icon.
        unsafe { DestroyIcon(self.0) };
    }
}

pub(crate) struct WindowIcons {
    window: HWND,
    dpi: u32,
    small: NativeIcon,
    large: NativeIcon,
}

impl WindowIcons {
    /// The caller must own the live window on the current UI thread.
    pub(crate) unsafe fn apply(current: &mut Option<Self>, window: HWND) {
        let dpi = unsafe { GetDpiForWindow(window) };
        if dpi == 0
            || current
                .as_ref()
                .is_some_and(|i| i.window == window && i.dpi == dpi)
        {
            return;
        }
        let (Some(small), Some(large)) = (
            NativeIcon::load(unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) }),
            NativeIcon::load(unsafe { GetSystemMetricsForDpi(SM_CXICON, dpi) }),
        ) else {
            return;
        };
        let next = Self {
            window,
            dpi,
            small,
            large,
        };
        // Windows borrows both handles. Replace both before dropping the old pair.
        unsafe {
            SendMessageW(
                window,
                WM_SETICON,
                ICON_SMALL as usize,
                next.small.0 as isize,
            );
            SendMessageW(window, WM_SETICON, ICON_BIG as usize, next.large.0 as isize);
        }
        *current = Some(next);
    }
}

/// Straight RGBA from the same build-time resampling pass as the Windows icon.
pub fn rgba(size: u32, connected: bool) -> Vec<u8> {
    macro_rules! frame {
        ($($n:literal),+) => {
            match size {
                $($n => include_bytes!(concat!(env!("OUT_DIR"), "/roxi-", $n, ".rgba")).to_vec(),)+
                _ => panic!("未打包的图标尺寸 {size}"),
            }
        };
    }
    let mut pixels = frame!(16, 20, 24, 32, 48, 64, 128, 256);
    if !connected {
        // Only the idle tray icon uses the lavender tint. Keep alpha unchanged.
        for [r, g, b, a] in pixels.as_chunks_mut::<4>().0 {
            if *a == 0 {
                continue;
            }
            let luma = (54 * u16::from(*r) + 183 * u16::from(*g) + 19 * u16::from(*b) + 128) / 256;
            [*r, *g, *b] = [200, 178, 233].map(|t| ((3 * luma + t + 2) / 4) as u8);
        }
    }
    pixels
}
