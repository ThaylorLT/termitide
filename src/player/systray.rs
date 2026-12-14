use crate::player::ipc::DaemonRequest;

#[cfg(any(windows, test))]
pub const TRAY_MENU_PLAY_PAUSE: usize = 1001;
#[cfg(any(windows, test))]
pub const TRAY_MENU_NEXT: usize = 1002;
#[cfg(any(windows, test))]
pub const TRAY_MENU_PREV: usize = 1003;
#[cfg(any(windows, test))]
pub const TRAY_MENU_CLOSE_APP: usize = 1004;

pub const ICON_SIZE: i32 = 32;

/// Action triggered by clicking an item in the system tray menu.
#[derive(Debug)]
pub enum TrayAction {
    Request(DaemonRequest),
    CloseApp,
}

/// Map a system tray menu command ID to a `TrayAction`.
#[cfg(any(windows, test))]
pub fn menu_id_to_action(id: usize) -> Option<TrayAction> {
    match id {
        TRAY_MENU_PLAY_PAUSE => Some(TrayAction::Request(DaemonRequest::Toggle)),
        TRAY_MENU_NEXT => Some(TrayAction::Request(DaemonRequest::Next)),
        TRAY_MENU_PREV => Some(TrayAction::Request(DaemonRequest::Prev)),
        TRAY_MENU_CLOSE_APP => Some(TrayAction::CloseApp),
        _ => None,
    }
}

/// Generate a crisp 32x32 RGBA pixel buffer for the Termitide tray icon:
/// dark `#080B0F` badge with a 1px `#39C5CF` cyan border and centered cyan diamond (`◆`).
pub fn build_icon_rgba() -> Vec<u8> {
    let size = ICON_SIZE as usize;
    let mut pixels = vec![0u8; size * size * 4];
    let center = (size as f32 - 1.0) / 2.0;

    for y in 0..size {
        for x in 0..size {
            let idx = (y * size + x) * 4;
            let dx = (x as f32 - center).abs();
            let dy = (y as f32 - center).abs();
            let manhattan = dx + dy;

            let is_corner = (x == 0 || x == size - 1) && (y == 0 || y == size - 1);
            if is_corner {
                // Transparent 1px outer corners for a clean badge silhouette.
                pixels[idx..idx + 4].copy_from_slice(&[0, 0, 0, 0]);
            } else if x == 0 || x == size - 1 || y == 0 || y == size - 1 {
                // 1px cyan border (#39C5CF)
                pixels[idx..idx + 4].copy_from_slice(&[0x39, 0xC5, 0xCF, 0xFF]);
            } else if manhattan <= 9.5 {
                // Centered cyan diamond (◆)
                pixels[idx..idx + 4].copy_from_slice(&[0x39, 0xC5, 0xCF, 0xFF]);
            } else {
                // Dark terminal background (#080B0F)
                pixels[idx..idx + 4].copy_from_slice(&[0x08, 0x0B, 0x0F, 0xFF]);
            }
        }
    }

    pixels
}

/// Convert the 32x32 RGBA icon to ARGB32 network byte order (`[A, R, G, B]`)
/// as required by the Linux freedesktop StatusNotifierItem D-Bus specification.
#[cfg(any(target_os = "linux", test))]
pub fn build_icon_argb_be() -> Vec<u8> {
    let rgba = build_icon_rgba();
    let mut argb = Vec::with_capacity(rgba.len());
    for chunk in rgba.chunks_exact(4) {
        argb.push(chunk[3]); // A
        argb.push(chunk[0]); // R
        argb.push(chunk[1]); // G
        argb.push(chunk[2]); // B
    }
    argb
}

// ============================================================================
// Linux System Tray (pure-Rust StatusNotifierItem via `ksni` over D-Bus)
// Works on GNOME (AppIndicator), KDE Plasma, Waybar/Hyprland, Sway, XFCE, etc.
// ============================================================================

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use ksni::{menu::StandardItem, Category, Icon, MenuItem, Tray, TrayMethods};
    use std::sync::{Arc, Mutex};
    use tokio::sync::mpsc;

    struct TermitideTray {
        tx: mpsc::UnboundedSender<TrayAction>,
    }

    impl TermitideTray {
        fn send(&self, action: TrayAction) {
            let _ = self.tx.send(action);
        }
    }

    impl Tray for TermitideTray {
        fn id(&self) -> String {
            "termitide-daemon".into()
        }

        fn title(&self) -> String {
            "Termitide".into()
        }

        fn category(&self) -> Category {
            Category::ApplicationStatus
        }

        fn icon_pixmap(&self) -> Vec<Icon> {
            vec![Icon {
                width: ICON_SIZE,
                height: ICON_SIZE,
                data: build_icon_argb_be(),
            }]
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            self.send(TrayAction::Request(DaemonRequest::Toggle));
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            vec![
                StandardItem {
                    label: "◆ Termitide".into(),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
                StandardItem {
                    label: "Play / Pause".into(),
                    activate: Box::new(|this: &mut Self| {
                        this.send(TrayAction::Request(DaemonRequest::Toggle));
                    }),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "Next".into(),
                    activate: Box::new(|this: &mut Self| {
                        this.send(TrayAction::Request(DaemonRequest::Next));
                    }),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "Previous".into(),
                    activate: Box::new(|this: &mut Self| {
                        this.send(TrayAction::Request(DaemonRequest::Prev));
                    }),
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
                StandardItem {
                    label: "Close App".into(),
                    activate: Box::new(|this: &mut Self| {
                        this.send(TrayAction::CloseApp);
                    }),
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    pub struct SystrayHandle {
        inner: Arc<Mutex<Option<ksni::Handle<TermitideTray>>>>,
    }

    impl SystrayHandle {
        pub fn start(tx: mpsc::UnboundedSender<TrayAction>) -> Self {
            let inner: Arc<Mutex<Option<ksni::Handle<TermitideTray>>>> =
                Arc::new(Mutex::new(None));
            let slot = Arc::clone(&inner);
            tokio::spawn(async move {
                let tray = TermitideTray { tx };
                // Fails gracefully in headless/SSH/CI environments without a session D-Bus.
                if let Ok(handle) = tray.spawn().await {
                    if let Ok(mut guard) = slot.lock() {
                        *guard = Some(handle);
                    }
                }
            });
            Self { inner }
        }
    }

    impl Drop for SystrayHandle {
        fn drop(&mut self) {
            if let Ok(mut guard) = self.inner.lock() {
                if let Some(handle) = guard.take() {
                    tokio::spawn(async move {
                        let _ = handle.shutdown().await;
                    });
                }
            }
        }
    }
}

// ============================================================================
// Windows System Tray (direct Win32 Shell_NotifyIconW + Popup Menu, zero crates)
// ============================================================================

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use tokio::sync::mpsc;

    const WM_NULL: u32 = 0x0000;
    const WM_DESTROY: u32 = 0x0002;
    const WM_CLOSE: u32 = 0x0010;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_RBUTTONUP: u32 = 0x0205;
    const WM_CONTEXTMENU: u32 = 0x007B;
    const WM_APP: u32 = 0x8000;
    const WM_TRAYICON: u32 = WM_APP + 1;

    const NIM_ADD: u32 = 0x0000_0000;
    const NIM_DELETE: u32 = 0x0000_0002;
    const NIF_MESSAGE: u32 = 0x0000_0001;
    const NIF_ICON: u32 = 0x0000_0002;
    const NIF_TIP: u32 = 0x0000_0004;

    const MF_STRING: u32 = 0x0000_0000;
    const MF_GRAYED: u32 = 0x0000_0001;
    const MF_SEPARATOR: u32 = 0x0000_0800;

    const TPM_RIGHTBUTTON: u32 = 0x0002;
    const TPM_NONOTIFY: u32 = 0x0080;
    const TPM_RETURNCMD: u32 = 0x0100;

    const BI_RGB: u32 = 0;
    const DIB_RGB_COLORS: u32 = 0;
    const GWLP_USERDATA: i32 = -21;

    type Hwnd = *mut c_void;
    type Hinstance = *mut c_void;
    type Hicon = *mut c_void;
    type Hmenu = *mut c_void;
    type Hbitmap = *mut c_void;
    type Hdc = *mut c_void;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: Hwnd,
        message: u32,
        w_param: usize,
        l_param: isize,
        time: u32,
        pt: Point,
    }

    #[repr(C)]
    struct WndClassW {
        style: u32,
        lpfn_wnd_proc: unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: Hinstance,
        h_icon: Hicon,
        h_cursor: *mut c_void,
        hbr_background: *mut c_void,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
    }

    #[repr(C)]
    struct NotifyIconDataW {
        cb_size: u32,
        h_wnd: Hwnd,
        u_id: u32,
        u_flags: u32,
        u_callback_message: u32,
        h_icon: Hicon,
        sz_tip: [u16; 128],
        dw_state: u32,
        dw_state_mask: u32,
        sz_info: [u16; 256],
        u_timeout_or_version: u32,
        sz_info_title: [u16; 64],
        dw_info_flags: u32,
        guid_item: [u8; 16],
        h_balloon_icon: Hicon,
    }

    #[repr(C)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[repr(C)]
    struct IconInfo {
        f_icon: i32,
        x_hotspot: u32,
        y_hotspot: u32,
        hbm_mask: Hbitmap,
        hbm_color: Hbitmap,
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassW(lp_wnd_class: *const WndClassW) -> u16;
        fn CreateWindowExW(
            dw_ex_style: u32,
            lp_class_name: *const u16,
            lp_window_name: *const u16,
            dw_style: u32,
            x: i32,
            y: i32,
            n_width: i32,
            n_height: i32,
            h_wnd_parent: Hwnd,
            h_menu: Hmenu,
            h_instance: Hinstance,
            lp_param: *mut c_void,
        ) -> Hwnd;
        fn DefWindowProcW(h_wnd: Hwnd, msg: u32, w_param: usize, l_param: isize) -> isize;
        fn DestroyWindow(h_wnd: Hwnd) -> i32;
        fn PostQuitMessage(n_exit_code: i32);
        fn PostMessageW(h_wnd: Hwnd, msg: u32, w_param: usize, l_param: isize) -> i32;
        fn GetMessageW(
            lp_msg: *mut Msg,
            h_wnd: Hwnd,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
        ) -> i32;
        fn TranslateMessage(lp_msg: *const Msg) -> i32;
        fn DispatchMessageW(lp_msg: *const Msg) -> isize;
        fn SetWindowLongPtrW(h_wnd: Hwnd, n_index: i32, dw_new_long: isize) -> isize;
        fn GetWindowLongPtrW(h_wnd: Hwnd, n_index: i32) -> isize;
        fn CreatePopupMenu() -> Hmenu;
        fn AppendMenuW(
            h_menu: Hmenu,
            u_flags: u32,
            u_id_new_item: usize,
            lp_new_item: *const u16,
        ) -> i32;
        fn TrackPopupMenu(
            h_menu: Hmenu,
            u_flags: u32,
            x: i32,
            y: i32,
            n_reserved: i32,
            h_wnd: Hwnd,
            prc_rect: *const c_void,
        ) -> i32;
        fn DestroyMenu(h_menu: Hmenu) -> i32;
        fn SetForegroundWindow(h_wnd: Hwnd) -> i32;
        fn GetCursorPos(lp_point: *mut Point) -> i32;
        fn CreateIconIndirect(piconinfo: *const IconInfo) -> Hicon;
        fn DestroyIcon(h_icon: Hicon) -> i32;
        fn GetDC(h_wnd: Hwnd) -> Hdc;
        fn ReleaseDC(h_wnd: Hwnd, h_dc: Hdc) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn Shell_NotifyIconW(dw_message: u32, lp_data: *mut NotifyIconDataW) -> i32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateDIBSection(
            hdc: Hdc,
            pbmi: *const BitmapInfoHeader,
            usage: u32,
            ppv_bits: *mut *mut c_void,
            h_section: *mut c_void,
            offset: u32,
        ) -> Hbitmap;
        fn CreateBitmap(
            n_width: i32,
            n_height: i32,
            n_planes: u32,
            n_bit_count: u32,
            lp_bits: *const c_void,
        ) -> Hbitmap;
        fn DeleteObject(ho: *mut c_void) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> Hinstance;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn create_termitide_hicon() -> Hicon {
        let rgba = build_icon_rgba();
        let bmi = BitmapInfoHeader {
            bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
            bi_width: ICON_SIZE,
            bi_height: -ICON_SIZE, // top-down DIB
            bi_planes: 1,
            bi_bit_count: 32,
            bi_compression: BI_RGB,
            bi_size_image: 0,
            bi_x_pels_per_meter: 0,
            bi_y_pels_per_meter: 0,
            bi_clr_used: 0,
            bi_clr_important: 0,
        };

        let hdc = GetDC(null_mut());
        let mut bits: *mut c_void = null_mut();
        let hbm_color = CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        ReleaseDC(null_mut(), hdc);
        if hbm_color.is_null() || bits.is_null() {
            return null_mut();
        }

        // Convert RGBA -> BGRA for Windows 32-bit DIB.
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, rgba.len());
        for (src_px, dst_px) in rgba.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
            dst_px[0] = src_px[2]; // B
            dst_px[1] = src_px[1]; // G
            dst_px[2] = src_px[0]; // R
            dst_px[3] = src_px[3]; // A
        }

        let mask_len = ((ICON_SIZE as usize) * (ICON_SIZE as usize)) / 8;
        let mask_bytes = vec![0u8; mask_len];
        let hbm_mask = CreateBitmap(ICON_SIZE, ICON_SIZE, 1, 1, mask_bytes.as_ptr() as *const c_void);

        let info = IconInfo {
            f_icon: 1,
            x_hotspot: 0,
            y_hotspot: 0,
            hbm_mask,
            hbm_color,
        };
        let hicon = CreateIconIndirect(&info);

        if !hbm_color.is_null() {
            DeleteObject(hbm_color);
        }
        if !hbm_mask.is_null() {
            DeleteObject(hbm_mask);
        }
        hicon
    }

    struct TrayWndState {
        tx: mpsc::UnboundedSender<TrayAction>,
    }

    unsafe fn show_tray_menu(hwnd: Hwnd, tx: &mpsc::UnboundedSender<TrayAction>) {
        let hmenu = CreatePopupMenu();
        if hmenu.is_null() {
            return;
        }
        let header = to_wide("Termitide");
        let play_pause = to_wide("Play / Pause");
        let next = to_wide("Next");
        let prev = to_wide("Previous");
        let close_app = to_wide("Close App");

        AppendMenuW(hmenu, MF_STRING | MF_GRAYED, 0, header.as_ptr());
        AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
        AppendMenuW(hmenu, MF_STRING, TRAY_MENU_PLAY_PAUSE, play_pause.as_ptr());
        AppendMenuW(hmenu, MF_STRING, TRAY_MENU_NEXT, next.as_ptr());
        AppendMenuW(hmenu, MF_STRING, TRAY_MENU_PREV, prev.as_ptr());
        AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
        AppendMenuW(hmenu, MF_STRING, TRAY_MENU_CLOSE_APP, close_app.as_ptr());

        let mut pt = Point { x: 0, y: 0 };
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            hmenu,
            TPM_RIGHTBUTTON | TPM_NONOTIFY | TPM_RETURNCMD,
            pt.x,
            pt.y,
            0,
            hwnd,
            null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(hmenu);

        if cmd > 0 {
            if let Some(action) = menu_id_to_action(cmd as usize) {
                let _ = tx.send(action);
            }
        }
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: Hwnd,
        msg: u32,
        w_param: usize,
        l_param: isize,
    ) -> isize {
        match msg {
            WM_TRAYICON => {
                let event = (l_param as u32) & 0xFFFF;
                if event == WM_RBUTTONUP || event == WM_LBUTTONUP || event == WM_CONTEXTMENU {
                    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const TrayWndState;
                    if !ptr.is_null() {
                        show_tray_menu(hwnd, &(*ptr).tx);
                    }
                }
                0
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, w_param, l_param),
        }
    }

    pub struct SystrayHandle {
        hwnd_raw: usize,
    }

    impl SystrayHandle {
        pub fn start(tx: mpsc::UnboundedSender<TrayAction>) -> Self {
            let (hwnd_tx, hwnd_rx) = std::sync::mpsc::channel::<usize>();

            let spawned = std::thread::Builder::new()
                .name("termitide-win-systray".into())
                .spawn(move || unsafe {
                    let h_instance = GetModuleHandleW(null());
                    let class_name = to_wide("TermitideSystrayClass");
                    let wc = WndClassW {
                        style: 0,
                        lpfn_wnd_proc: tray_wnd_proc,
                        cb_cls_extra: 0,
                        cb_wnd_extra: 0,
                        h_instance,
                        h_icon: null_mut(),
                        h_cursor: null_mut(),
                        hbr_background: null_mut(),
                        lpsz_menu_name: null(),
                        lpsz_class_name: class_name.as_ptr(),
                    };
                    let _ = RegisterClassW(&wc);

                    let title = to_wide("Termitide");
                    let hwnd = CreateWindowExW(
                        0,
                        class_name.as_ptr(),
                        title.as_ptr(),
                        0,
                        0,
                        0,
                        0,
                        0,
                        null_mut(),
                        null_mut(),
                        h_instance,
                        null_mut(),
                    );
                    if hwnd.is_null() {
                        let _ = hwnd_tx.send(0);
                        return;
                    }

                    let state = Box::new(TrayWndState { tx });
                    let state_ptr = Box::into_raw(state);
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);

                    let hicon = create_termitide_hicon();
                    let mut nid: NotifyIconDataW = std::mem::zeroed();
                    nid.cb_size = std::mem::size_of::<NotifyIconDataW>() as u32;
                    nid.h_wnd = hwnd;
                    nid.u_id = 1;
                    nid.u_flags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
                    nid.u_callback_message = WM_TRAYICON;
                    nid.h_icon = hicon;

                    let tip = "Termitide — TIDAL Player";
                    for (dst, src) in nid.sz_tip.iter_mut().zip(tip.encode_utf16()) {
                        *dst = src;
                    }

                    let added = Shell_NotifyIconW(NIM_ADD, &mut nid) != 0;
                    let _ = hwnd_tx.send(if added { hwnd as usize } else { 0 });

                    if added {
                        let mut msg: Msg = std::mem::zeroed();
                        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                        let _ = Shell_NotifyIconW(NIM_DELETE, &mut nid);
                    }

                    if !hicon.is_null() {
                        DestroyIcon(hicon);
                    }
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    drop(Box::from_raw(state_ptr));
                });

            let hwnd_raw = if spawned.is_ok() {
                hwnd_rx
                    .recv_timeout(std::time::Duration::from_millis(800))
                    .unwrap_or(0)
            } else {
                0
            };

            Self { hwnd_raw }
        }
    }

    impl Drop for SystrayHandle {
        fn drop(&mut self) {
            if self.hwnd_raw != 0 {
                unsafe {
                    let _ = PostMessageW(self.hwnd_raw as Hwnd, WM_CLOSE, 0, 0);
                }
                self.hwnd_raw = 0;
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod platform {
    use super::*;
    use tokio::sync::mpsc;

    pub struct SystrayHandle;

    impl SystrayHandle {
        pub fn start(_tx: mpsc::UnboundedSender<TrayAction>) -> Self {
            Self
        }
    }
}

pub use platform::SystrayHandle;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_tray_menu_ids_to_actions() {
        assert!(matches!(
            menu_id_to_action(TRAY_MENU_PLAY_PAUSE),
            Some(TrayAction::Request(DaemonRequest::Toggle))
        ));
        assert!(matches!(
            menu_id_to_action(TRAY_MENU_NEXT),
            Some(TrayAction::Request(DaemonRequest::Next))
        ));
        assert!(matches!(
            menu_id_to_action(TRAY_MENU_PREV),
            Some(TrayAction::Request(DaemonRequest::Prev))
        ));
        assert!(matches!(
            menu_id_to_action(TRAY_MENU_CLOSE_APP),
            Some(TrayAction::CloseApp)
        ));
        assert!(menu_id_to_action(9999).is_none());
    }

    #[test]
    fn generates_valid_32x32_rgba_and_argb_icons() {
        let rgba = build_icon_rgba();
        assert_eq!(rgba.len(), (ICON_SIZE as usize) * (ICON_SIZE as usize) * 4);
        // Center pixel should be cyan (#39C5CF, alpha 255).
        let center = (16 * 32 + 16) * 4;
        assert_eq!(&rgba[center..center + 4], &[0x39, 0xC5, 0xCF, 0xFF]);

        let argb = build_icon_argb_be();
        assert_eq!(argb.len(), rgba.len());
        assert_eq!(&argb[center..center + 4], &[0xFF, 0x39, 0xC5, 0xCF]);
    }
}
