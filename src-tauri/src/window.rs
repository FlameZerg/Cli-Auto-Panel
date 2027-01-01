use tauri::Manager;
use tauri_plugin_window_state::{StateFlags, WindowExt};

pub const STATE_FLAGS: StateFlags = StateFlags::SIZE.union(StateFlags::MAXIMIZED);

pub fn show_initial(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let window = app.get_webview_window("main").ok_or(tauri::Error::WindowNotFound)?;

    // Windows 最大化会触发多次显示。先遮挡合成画面，避免普通窗口和放大动画提前露出。
    #[cfg(windows)]
    let present = {
        use windows::core::BOOL;
        use windows::Win32::Graphics::Dwm::{
            DwmFlush, DwmSetWindowAttribute, DWMWA_CLOAK, DWMWA_TRANSITIONS_FORCEDISABLED,
        };

        let hwnd = window.hwnd()?;
        let set_flag = move |attribute, enabled: bool| {
            let value = BOOL::from(enabled);
            // HWND 属于当前主窗口，两个属性都按值读取一个 Win32 BOOL。
            unsafe {
                DwmSetWindowAttribute(
                    hwnd, attribute, std::ptr::from_ref(&value).cast(), size_of::<BOOL>() as u32,
                )
            }
        };
        set_flag(DWMWA_CLOAK, true)?;
        set_flag(DWMWA_TRANSITIONS_FORCEDISABLED, true)?;
        move || {
            // 等待当前帧提交后解除遮挡，后续用户操作沿用系统动画。
            unsafe { DwmFlush()? };
            set_flag(DWMWA_CLOAK, false)?;
            set_flag(DWMWA_TRANSITIONS_FORCEDISABLED, false)
        }
    };

    window.restore_state(STATE_FLAGS)?;
    window.show()?;
    #[cfg(windows)]
    present()?;
    Ok(())
}
