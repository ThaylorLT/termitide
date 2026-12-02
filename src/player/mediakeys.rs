#[cfg(any(windows, test))]
use crate::player::ipc::DaemonRequest;

#[cfg(any(windows, test))]
pub const HOTKEY_PLAY_PAUSE: usize = 1;
#[cfg(any(windows, test))]
pub const HOTKEY_NEXT_TRACK: usize = 2;
#[cfg(any(windows, test))]
pub const HOTKEY_PREV_TRACK: usize = 3;
#[cfg(any(windows, test))]
pub const HOTKEY_STOP: usize = 4;

/// Map a registered media hotkey ID to the corresponding player daemon request.
#[cfg(any(windows, test))]
pub fn hotkey_id_to_request(id: usize) -> Option<DaemonRequest> {
    match id {
        HOTKEY_PLAY_PAUSE => Some(DaemonRequest::Toggle),
        HOTKEY_NEXT_TRACK => Some(DaemonRequest::Next),
        HOTKEY_PREV_TRACK => Some(DaemonRequest::Prev),
        HOTKEY_STOP => Some(DaemonRequest::Pause),
        _ => None,
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ffi::c_void;
    use tokio::sync::mpsc;

    const MOD_NOREPEAT: u32 = 0x4000;
    const VK_MEDIA_NEXT_TRACK: u32 = 0xB0;
    const VK_MEDIA_PREV_TRACK: u32 = 0xB1;
    const VK_MEDIA_STOP: u32 = 0xB2;
    const VK_MEDIA_PLAY_PAUSE: u32 = 0xB3;
    const WM_HOTKEY: u32 = 0x0312;
    const WM_QUIT: u32 = 0x0012;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: *mut c_void,
        message: u32,
        w_param: usize,
        l_param: isize,
        time: u32,
        pt: Point,
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterHotKey(h_wnd: *mut c_void, id: i32, fs_modifiers: u32, vk: u32) -> i32;
        fn UnregisterHotKey(h_wnd: *mut c_void, id: i32) -> i32;
        fn GetMessageW(
            lp_msg: *mut Msg,
            h_wnd: *mut c_void,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
        ) -> i32;
        fn PostThreadMessageW(id_thread: u32, msg: u32, w_param: usize, l_param: isize) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentThreadId() -> u32;
    }

    /// Background thread that registers Windows global media keys (`Play/Pause`, `Next`, `Prev`,
    /// `Stop`) via `RegisterHotKey` and forwards presses to the built-in audio daemon.
    pub struct MediaKeyListener {
        thread_id: Option<u32>,
    }

    impl MediaKeyListener {
        pub fn start(tx: mpsc::UnboundedSender<DaemonRequest>) -> Self {
            let (tid_tx, tid_rx) = std::sync::mpsc::channel::<u32>();

            let spawned = std::thread::Builder::new()
                .name("termitide-win-mediakeys".into())
                .spawn(move || {
                    let bindings: [(i32, u32); 4] = [
                        (HOTKEY_PLAY_PAUSE as i32, VK_MEDIA_PLAY_PAUSE),
                        (HOTKEY_NEXT_TRACK as i32, VK_MEDIA_NEXT_TRACK),
                        (HOTKEY_PREV_TRACK as i32, VK_MEDIA_PREV_TRACK),
                        (HOTKEY_STOP as i32, VK_MEDIA_STOP),
                    ];

                    let mut registered = Vec::new();
                    unsafe {
                        for (id, vk) in bindings {
                            if RegisterHotKey(std::ptr::null_mut(), id, MOD_NOREPEAT, vk) != 0 {
                                registered.push(id);
                            }
                        }
                        let tid = GetCurrentThreadId();
                        let _ = tid_tx.send(tid);

                        if registered.is_empty() {
                            return;
                        }

                        let mut msg: Msg = std::mem::zeroed();
                        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                            if msg.message == WM_HOTKEY {
                                if let Some(req) = hotkey_id_to_request(msg.w_param) {
                                    if tx.send(req).is_err() {
                                        break;
                                    }
                                }
                            }
                        }

                        for id in registered {
                            let _ = UnregisterHotKey(std::ptr::null_mut(), id);
                        }
                    }
                });

            let thread_id = if spawned.is_ok() {
                tid_rx
                    .recv_timeout(std::time::Duration::from_millis(500))
                    .ok()
            } else {
                None
            };

            Self { thread_id }
        }
    }

    impl Drop for MediaKeyListener {
        fn drop(&mut self) {
            if let Some(tid) = self.thread_id.take() {
                unsafe {
                    let _ = PostThreadMessageW(tid, WM_QUIT, 0, 0);
                }
            }
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use crate::player::ipc::DaemonRequest;
    use tokio::sync::mpsc;

    pub struct MediaKeyListener;

    impl MediaKeyListener {
        pub fn start(_tx: mpsc::UnboundedSender<DaemonRequest>) -> Self {
            Self
        }
    }
}

pub use platform::MediaKeyListener;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_media_hotkey_ids_to_daemon_requests() {
        assert!(matches!(
            hotkey_id_to_request(HOTKEY_PLAY_PAUSE),
            Some(DaemonRequest::Toggle)
        ));
        assert!(matches!(
            hotkey_id_to_request(HOTKEY_NEXT_TRACK),
            Some(DaemonRequest::Next)
        ));
        assert!(matches!(
            hotkey_id_to_request(HOTKEY_PREV_TRACK),
            Some(DaemonRequest::Prev)
        ));
        assert!(matches!(
            hotkey_id_to_request(HOTKEY_STOP),
            Some(DaemonRequest::Pause)
        ));
        assert!(hotkey_id_to_request(999).is_none());
    }
}
