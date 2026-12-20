//! Reserve Ctrl+F for the main window's search, without disabling other WebView2 keys.
use tauri::{Manager, WebviewWindow};
use webview2_com::{
    AcceleratorKeyPressedEventHandler,
    Microsoft::Web::WebView2::Win32::{
        ICoreWebView2AcceleratorKeyPressedEventArgs2, COREWEBVIEW2_KEY_EVENT_KIND,
        COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN,
    },
};
use windows::core::Interface;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_F, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};

pub(crate) fn install(window: &WebviewWindow) {
    let app = window.app_handle().clone();
    let label = window.label().to_owned();
    let _ = window.with_webview(move |webview| unsafe {
        let controller = webview.controller();
        let handler = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let mut key = 0;
            let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
            args.VirtualKey(&mut key)?;
            args.KeyEventKind(&mut kind)?;
            let pressed = |code: VIRTUAL_KEY| GetKeyState(i32::from(code.0)) < 0;
            if key != u32::from(VK_F.0) || kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                || !pressed(VK_CONTROL)
                || [VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN].into_iter().any(pressed)
            {
                return Ok(());
            }
            if let Ok(args2) = args.cast::<ICoreWebView2AcceleratorKeyPressedEventArgs2>() {
                // Suppress the browser Find bar while still delivering the DOM keydown.
                return args2.SetIsBrowserAcceleratorKeyEnabled(false);
            }
            // Old runtimes lack per-key control. Mark only Ctrl+F handled and defer
            // delivery so we never call back into WebView2 inside its synchronous event.
            args.SetHandled(true)?;
            let target = label.clone();
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                if let Some(win) = handle.get_webview_window(&target) {
                    let _ = win.eval("window.dispatchEvent(new Event('shandian-focus-search'))");
                }
            });
            Ok(())
        }));
        let mut token = 0;
        let _ = controller.add_AcceleratorKeyPressed(&handler, &mut token);
    });
}
