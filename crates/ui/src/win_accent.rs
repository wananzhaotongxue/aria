//! Windows 窗口外观微调（DWM 合成属性与窗口几何）。
//!
//! 这里集中了 UI 层唯一的 unsafe 例外，原因有三个：
//!
//! 1. 桌面歌词浮窗只要文字，必须把 GPUI 与其背后 DWM 的底色、圆角、描边全部关掉。
//!    GPUI 的 `WindowBackgroundAppearance::Transparent` 在 Windows 上会设置
//!    `ACCENT_ENABLE_TRANSPARENTGRADIENT`，DWM 会给整个窗口铺一层浅色渐变；
//!    Win11 还会额外加圆角、描边和投影，所以需要逐个属性关掉。
//! 2. 主窗口要「半透明亚克力」。只有 DWM 的系统背景材质能在窗口背后做高斯模糊，
//!    GPUI 的 accent 只能铺一层不模糊的玻璃，必须改用 `DWMWA_SYSTEMBACKDROP_TYPE`。
//! 3. 浮窗的显隐是「销毁再重建」，位置必须自己记住。`window_origin` 直接向 Win32
//!    要窗口的屏幕坐标：原生标题栏拖动期间，GPUI 缓存的位置不一定及时刷新。
//!
//! GPUI 没有暴露这些 Win32 调用，所以由模块级的 `allow(unsafe_code)` 明确圈定范围。
#![allow(unsafe_code)]

#[cfg(target_os = "windows")]
use core::ffi::c_void;

#[cfg(target_os = "windows")]
#[repr(C)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

/// 从已加载的 DLL 里取函数地址（`GetModuleHandleA` 不增加引用计数）
#[cfg(target_os = "windows")]
unsafe fn symbol(module: &core::ffi::CStr, name: &core::ffi::CStr) -> Option<*const c_void> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleA(name: *const u8) -> isize;
        fn GetProcAddress(module: isize, name: *const u8) -> *const c_void;
    }

    // SAFETY: 只是查已加载模块的符号表，两个字符串都以 NUL 结尾且在本调用内有效
    let module = unsafe { GetModuleHandleA(module.as_ptr().cast()) };
    if module == 0 {
        return None;
    }
    // SAFETY: module 非空即已加载的 DLL 句柄
    let proc = unsafe { GetProcAddress(module, name.as_ptr().cast()) };
    (!proc.is_null()).then_some(proc)
}

/// 取窗口的原生 HWND
#[cfg(target_os = "windows")]
fn hwnd(window: &impl raw_window_handle::HasWindowHandle) -> Option<isize> {
    use raw_window_handle::RawWindowHandle;

    match raw_window_handle::HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get() as isize),
        _ => None,
    }
}

/// 调用 `DwmSetWindowAttribute`（属性值与结构见 dwmapi.h）
#[cfg(target_os = "windows")]
fn dwm_set(hwnd: isize, attribute: u32, value: u32) {
    type DwmSetWindowAttributeFn =
        unsafe extern "system" fn(isize, u32, *const c_void, u32) -> i32;

    // SAFETY: 仅取符号地址；失败时直接放弃（窗口保留系统默认外观）
    let Some(proc) = (unsafe { symbol(c"dwmapi.dll", c"DwmSetWindowAttribute") }) else {
        return;
    };
    // SAFETY: 函数签名与 dwmapi.h 一致，value 在本调用期间有效
    let set_attribute: DwmSetWindowAttributeFn = unsafe { std::mem::transmute(proc) };
    // SAFETY: hwnd 取自 GPUI 窗口，value 以指针 + 字节长度传入，符合 API 约定
    unsafe {
        set_attribute(hwnd, attribute, (&raw const value).cast(), 4);
    }
}

/// 向 DWM 提交一份 accent 策略（state 见 ACCENT_* 常量）
#[cfg(target_os = "windows")]
fn apply_accent(hwnd: isize, state: u32, flags: u32, gradient_color: u32) {
    #[repr(C)]
    struct AccentPolicy {
        state: u32,
        flags: u32,
        gradient_color: u32,
        animation_id: u32,
    }

    #[repr(C)]
    struct WinCompAttrData {
        attribute: i32,
        data: *mut c_void,
        size_of_data: usize,
    }

    /// `WCA_ACCENT_POLICY`
    const WCA_ACCENT_POLICY: i32 = 19;

    type SetWindowCompositionAttributeFn =
        unsafe extern "system" fn(isize, *mut WinCompAttrData) -> i32;

    // 该函数没有出现在 user32.lib 的导入表里，必须运行时从 user32.dll 取地址
    // SAFETY: 仅取符号地址，失败时保持现状
    let Some(proc) = (unsafe { symbol(c"user32.dll", c"SetWindowCompositionAttribute") }) else {
        return;
    };
    // SAFETY: 签名取自 Win32 文档
    let set_attribute: SetWindowCompositionAttributeFn = unsafe { std::mem::transmute(proc) };
    let mut policy = AccentPolicy {
        state,
        flags,
        gradient_color,
        animation_id: 0,
    };
    let mut data = WinCompAttrData {
        attribute: WCA_ACCENT_POLICY,
        data: (&raw mut policy).cast(),
        size_of_data: core::mem::size_of::<AccentPolicy>(),
    };
    // SAFETY: 结构体布局与 WINDOWCOMPOSITIONATTRIBDATA / ACCENT_POLICY 一致
    unsafe {
        set_attribute(hwnd, &raw mut data);
    }
}

/// 把 GPUI 设置的 accent 强调层重置为「关闭」
#[cfg(target_os = "windows")]
fn disable_accent(hwnd: isize) {
    /// `ACCENT_DISABLED`
    apply_accent(hwnd, 0, 0, 0);
}

/// 去掉窗口样式里的标题栏位（`WS_CAPTION` 含 `WS_BORDER`）与可调边框。
/// DWM 只给带这些样式的顶层窗口画 1px 黑色描边和投影，去掉后浮窗才是纯文字。
#[cfg(target_os = "windows")]
fn strip_frame(hwnd: isize) {
    /// `GWL_STYLE`
    const GWL_STYLE: i32 = -16;
    /// `WS_CAPTION`（= `WS_BORDER | WS_DLGFRAME`）
    const WS_CAPTION: isize = 0x00C0_0000;
    /// `WS_THICKFRAME`
    const WS_THICKFRAME: isize = 0x0004_0000;
    /// `SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER | SWP_FRAMECHANGED`
    const SWP_FLAGS: u32 = 0x0001 | 0x0002 | 0x0004 | 0x0020;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetWindowLongPtrW(hwnd: isize, index: i32) -> isize;
        fn SetWindowLongPtrW(hwnd: isize, index: i32, value: isize) -> isize;
        fn SetWindowPos(
            hwnd: isize,
            insert_after: isize,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> i32;
    }

    // SAFETY: 标准样式读写；hwnd 取自 GPUI 窗口；`SWP_FRAMECHANGED` 让系统按新样式重算非客户区
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        SetWindowLongPtrW(hwnd, GWL_STYLE, style & !(WS_CAPTION | WS_THICKFRAME));
        SetWindowPos(hwnd, 0, 0, 0, 0, 0, SWP_FLAGS);
    }
}

/// 把浮窗重新插回置顶层的最上方。
///
/// 只靠建窗时的 `WS_EX_TOPMOST` 不够用，有两种情况会让歌词被盖住：
///
/// 1. `strip_frame` 改完 `GWL_STYLE` 后必须 `SetWindowPos(SWP_FRAMECHANGED)`
///    才会生效，而这次重算会丢掉 `WS_EX_TOPMOST`，窗口就跌回普通层；
/// 2. GPUI 后续创建的其它 PopUp 窗口（菜单、对话框）同样带 `WS_EX_TOPMOST`，
///    激活后会排到我们前面。
///
/// 所以这里既补齐扩展样式，又用 `HWND_TOPMOST` 重新插到置顶层顶部，
/// 保证桌面歌词始终最优先显示。
#[cfg(target_os = "windows")]
pub(crate) fn ensure_topmost(window: &impl raw_window_handle::HasWindowHandle) {
    let Some(hwnd) = hwnd(window) else {
        return;
    };

    /// `GWL_EXSTYLE`
    const GWL_EXSTYLE: i32 = -20;
    /// `WS_EX_TOPMOST`
    const WS_EX_TOPMOST: isize = 0x0000_0008;
    /// `HWND_TOPMOST`
    const HWND_TOPMOST: isize = -1;
    /// `SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE`
    const FLAGS: u32 = 0x0001 | 0x0002 | 0x0010;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetWindowLongPtrW(hwnd: isize, index: i32) -> isize;
        fn SetWindowLongPtrW(hwnd: isize, index: i32, value: isize) -> isize;
        fn SetWindowPos(
            hwnd: isize,
            insert_after: isize,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> i32;
    }

    // SAFETY: 标准扩展样式读写 + 仅调整 Z 序（不移动、不改尺寸、不抢焦点）
    unsafe {
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        if ex_style & WS_EX_TOPMOST == 0 {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_style | WS_EX_TOPMOST);
        }
        SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, FLAGS);
    }
}

/// 桌面歌词浮窗：关掉系统背景材质与全部窗口装饰，只留悬浮在桌面上的文字
#[cfg(target_os = "windows")]
pub(crate) fn disable_lyrics_backdrop(window: &impl raw_window_handle::HasWindowHandle) {
    let Some(hwnd) = hwnd(window) else {
        return;
    };

    // GPUI 的 Transparent accent 会铺一层浅色渐变，先清掉
    disable_accent(hwnd);

    // 标题栏样式不摘掉的话，DWM 一定会在窗口四周画一圈黑边 + 投影
    strip_frame(hwnd);

    /// `DWMWA_USE_IMMERSIVE_DARK_MODE`
    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    /// `DWMWA_NCRENDERING_POLICY`
    const DWMWA_NCRENDERING_POLICY: u32 = 2;
    /// `DWMNCRP_DISABLED`
    const DWMNCRP_DISABLED: u32 = 2;
    /// `DWMWA_WINDOW_CORNER_PREFERENCE`
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    /// `DWMWCP_DONOTROUND`
    const DWMWCP_DONOTROUND: u32 = 1;
    /// `DWMWA_BORDER_COLOR`
    const DWMWA_BORDER_COLOR: u32 = 34;
    /// `DWMWA_COLOR_NONE`
    const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;
    /// `DWMWA_SYSTEMBACKDROP_TYPE`
    const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
    /// `DWMSBT_NONE`（不要系统背景材质）
    const DWMSBT_NONE: u32 = 1;

    // 深色模式让系统不再给亮色描边
    dwm_set(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
    // 关掉非客户区渲染：窗口矩形内不画任何底色
    dwm_set(hwnd, DWMWA_NCRENDERING_POLICY, DWMNCRP_DISABLED);
    // 不要系统圆角与描边，否则文字周围会多出一圈轮廓
    dwm_set(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND);
    dwm_set(hwnd, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE);
    // 明确不要亚克力/云母材质
    dwm_set(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_NONE);

    // `strip_frame` 的 `SWP_FRAMECHANGED` 会把窗口挤出置顶层，这里补回来
    ensure_topmost(window);
}

/// 把浮窗的可见范围与命中范围都收缩到文字矩形（逻辑像素，相对窗口左上角）。
///
/// `SetWindowRgn` 会同时裁掉绘制与鼠标命中，所以矩形以外既看不见也点不到，
/// 鼠标会落到下面的窗口或桌面上；矩形以内仍然可以拖动浮窗。
#[cfg(target_os = "windows")]
pub(crate) fn set_lyrics_hit_region(
    window: &impl raw_window_handle::HasWindowHandle,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
) {
    let Some(hwnd) = hwnd(window) else {
        return;
    };

    type CreateRectRgnFn = unsafe extern "system" fn(i32, i32, i32, i32) -> isize;
    type SetWindowRgnFn = unsafe extern "system" fn(isize, isize, i32) -> i32;
    type DeleteObjectFn = unsafe extern "system" fn(isize) -> i32;
    type GetDpiForWindowFn = unsafe extern "system" fn(isize) -> u32;

    // SAFETY: 仅取符号地址；任何一个缺失就保持整窗命中（与旧行为一致）
    let (create_rgn, set_rgn, delete_object, get_dpi) = unsafe {
        (
            symbol(c"gdi32.dll", c"CreateRectRgn"),
            symbol(c"user32.dll", c"SetWindowRgn"),
            symbol(c"gdi32.dll", c"DeleteObject"),
            symbol(c"user32.dll", c"GetDpiForWindow"),
        )
    };
    let (Some(create_rgn), Some(set_rgn), Some(delete_object), Some(get_dpi)) =
        (create_rgn, set_rgn, delete_object, get_dpi)
    else {
        return;
    };
    // SAFETY: 四个函数签名都取自 Win32 文档
    let (create_rgn, set_rgn, delete_object, get_dpi): (
        CreateRectRgnFn,
        SetWindowRgnFn,
        DeleteObjectFn,
        GetDpiForWindowFn,
    ) = unsafe {
        (
            std::mem::transmute(create_rgn),
            std::mem::transmute(set_rgn),
            std::mem::transmute(delete_object),
            std::mem::transmute(get_dpi),
        )
    };

    // SAFETY: hwnd 有效；取不到 DPI 时按 100% 处理
    let dpi = unsafe { get_dpi(hwnd) };
    let scale = if dpi == 0 { 1.0 } else { f32::from(u16::try_from(dpi).unwrap_or(96)) / 96.0 };
    let left = (x * scale).round() as i32;
    let top = (y * scale).round() as i32;
    let right = ((x + width) * scale).round() as i32;
    let bottom = ((y + height) * scale).round() as i32;
    if right <= left || bottom <= top {
        return;
    }

    // SAFETY: 建一个矩形区域并交给窗口系统，尺寸取自上面的换算
    let region = unsafe { create_rgn(left, top, right, bottom) };
    if region == 0 {
        return;
    }
    // SAFETY: 成功后区域归系统所有（不能再释放），失败时自己删掉避免泄漏
    let ok = unsafe { set_rgn(hwnd, region, 1) };
    if ok == 0 {
        // SAFETY: region 仍是本调用创建的、当前有效的 GDI 对象
        unsafe {
            delete_object(region);
        }
    }
}

/// 主窗口：把客户区交给 DWM 绘制亚克力材质，得到真正的高斯模糊背景
#[cfg(target_os = "windows")]
pub(crate) fn enable_acrylic(window: &impl raw_window_handle::HasWindowHandle) {
    let Some(hwnd) = hwnd(window) else {
        return;
    };

    // 先关掉 GPUI 的旧式 accent（state 2/4），它会在整个窗口铺一层玻璃，且不受材质控制
    disable_accent(hwnd);

    /// `DWMWA_USE_IMMERSIVE_DARK_MODE`
    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    /// `DWMWA_SYSTEMBACKDROP_TYPE`
    const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
    /// `DWMSBT_TRANSIENTWINDOW`（亚克力）
    const DWMSBT_TRANSIENTWINDOW: u32 = 3;

    // 深色模式让系统给的材质偏暗，与深色画布更协调
    dwm_set(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
    // 交给 DWM 在窗口背后叠一层亚克力：背后内容先被高斯模糊，再与窗口内容合成
    dwm_set(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW);
}

/// 读取窗口在屏幕上的左上角坐标（逻辑像素）
#[cfg(target_os = "windows")]
pub(crate) fn window_origin(window: &impl raw_window_handle::HasWindowHandle) -> Option<(f32, f32)> {
    let hwnd = hwnd(window)?;

    type GetWindowRectFn = unsafe extern "system" fn(isize, *mut Rect) -> i32;
    type GetDpiForWindowFn = unsafe extern "system" fn(isize) -> u32;

    // SAFETY: 仅取符号地址；任何一个缺失都返回 None，调用方回退到 GPUI 的缓存位置
    let (get_window_rect, get_dpi) = unsafe {
        (
            symbol(c"user32.dll", c"GetWindowRect"),
            symbol(c"user32.dll", c"GetDpiForWindow"),
        )
    };
    let (Some(get_window_rect), Some(get_dpi)) = (get_window_rect, get_dpi) else {
        return None;
    };
    // SAFETY: 两个函数签名都取自 Win32 文档
    let (get_window_rect, get_dpi): (GetWindowRectFn, GetDpiForWindowFn) =
        unsafe { (std::mem::transmute(get_window_rect), std::mem::transmute(get_dpi)) };

    let mut rect = Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: hwnd 有效，rect 指向本栈帧内可写的 RECT
    if unsafe { get_window_rect(hwnd, &raw mut rect) } == 0 {
        return None;
    }
    // SAFETY: hwnd 有效；取不到 DPI 时按 100% 处理
    let dpi = unsafe { get_dpi(hwnd) };
    let scale = if dpi == 0 { 1.0 } else { f32::from(u16::try_from(dpi).unwrap_or(96)) / 96.0 };
    Some((rect.left as f32 / scale, rect.top as f32 / scale))
}

/// 把窗口移动到指定逻辑坐标（不改尺寸、不抢焦点、不改 Z 序）
#[cfg(target_os = "windows")]
pub(crate) fn move_window(window: &impl raw_window_handle::HasWindowHandle, x: f32, y: f32) {
    let Some(hwnd) = hwnd(window) else {
        return;
    };

    type SetWindowPosFn = unsafe extern "system" fn(isize, isize, i32, i32, i32, i32, u32) -> i32;
    type GetDpiForWindowFn = unsafe extern "system" fn(isize) -> u32;

    // SAFETY: 仅取符号地址，失败则保持 GPUI 自己的定位
    let (set_pos, get_dpi) = unsafe {
        (
            symbol(c"user32.dll", c"SetWindowPos"),
            symbol(c"user32.dll", c"GetDpiForWindow"),
        )
    };
    let (Some(set_pos), Some(get_dpi)) = (set_pos, get_dpi) else {
        return;
    };
    // SAFETY: 两个函数签名都取自 Win32 文档
    let (set_pos, get_dpi): (SetWindowPosFn, GetDpiForWindowFn) =
        unsafe { (std::mem::transmute(set_pos), std::mem::transmute(get_dpi)) };

    // SAFETY: hwnd 有效；取不到 DPI 时按 100% 处理
    let dpi = unsafe { get_dpi(hwnd) };
    let scale = if dpi == 0 { 1.0 } else { f32::from(u16::try_from(dpi).unwrap_or(96)) / 96.0 };
    let (x, y) = ((x * scale).round() as i32, (y * scale).round() as i32);

    /// `SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE`
    const FLAGS: u32 = 0x0001 | 0x0004 | 0x0010;

    // SAFETY: 只移动位置；宽高传 0 且带 SWP_NOSIZE，会被系统忽略
    unsafe {
        set_pos(hwnd, 0, x, y, 0, 0, FLAGS);
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn disable_lyrics_backdrop(_window: &impl raw_window_handle::HasWindowHandle) {}

#[cfg(not(target_os = "windows"))]
pub(crate) fn ensure_topmost(_window: &impl raw_window_handle::HasWindowHandle) {}

#[cfg(not(target_os = "windows"))]
pub(crate) fn set_lyrics_hit_region(
    _window: &impl raw_window_handle::HasWindowHandle,
    _x: f32,
    _y: f32,
    _width: f32,
    _height: f32,
) {
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn enable_acrylic(_window: &impl raw_window_handle::HasWindowHandle) {}

#[cfg(not(target_os = "windows"))]
pub(crate) fn window_origin(_window: &impl raw_window_handle::HasWindowHandle) -> Option<(f32, f32)> {
    None
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn move_window(_window: &impl raw_window_handle::HasWindowHandle, _x: f32, _y: f32) {}
