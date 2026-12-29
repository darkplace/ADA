//! Native Windows backend for ada-render using the system WebView2 runtime through
//! `webview2-com` / `windows` on the MSVC toolchain (WebView2LoaderStatic.lib; other Windows
//! toolchains fail at build time). A hidden Win32 window hosts the controller, every invocation
//! uses an ephemeral temporary user data folder with an unpredictable name, and network
//! `http://`/`https://` requests are blocked. Runtime/API failures are reported literally on
//! stderr with status 1; nothing is downloaded.

#[cfg(not(target_env = "msvc"))]
compile_error!(
    "ada-render's Windows backend requires the MSVC toolchain (target_env = \"msvc\") to link WebView2LoaderStatic.lib"
);

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler, CallDevToolsProtocolMethodCompletedHandler,
    CapturePreviewCompletedHandler, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, ExecuteScriptCompletedHandler,
    NavigationCompletedEventHandler, NavigationStartingEventHandler, NewWindowRequestedEventHandler,
    PrintToPdfCompletedHandler, ProcessFailedEventHandler, WebResourceRequestedEventHandler,
};
use windows::core::{w, BOOL, Error, HSTRING, Interface, PCWSTR, PWSTR};
use windows::Win32::Foundation::{E_FAIL, HGLOBAL, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, IStream, COINIT_APARTMENTTHREADED, STREAM_SEEK_SET,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE,
    PeekMessageW, RegisterClassExW, TranslateMessage, WINDOW_EX_STYLE, WNDCLASSEXW, WS_POPUP,
};

const TIMEOUT_MESSAGE_READY: &str =
    "timed out waiting for the HTML to load and window.__ready (15 s)";
const TIMEOUT_MESSAGE_FRAME: &str = "timed out rendering a frame (15 s)";
const TIMEOUT_MESSAGE_PDF_LOAD: &str = "timed out waiting for HTML to load for PDF export (15 s)";
const TIMEOUT_MESSAGE_PDF_PRINT: &str = "timed out printing HTML to PDF (15 s)";

const A4_WIDTH_INCHES: f64 = 8.27;
const A4_HEIGHT_INCHES: f64 = 11.69;
const MARGIN_INCHES: f64 = 0.35;

struct ComGuard {
    initialized: bool,
}

impl ComGuard {
    fn init() -> Result<Self, String> {
        // SAFETY: called on the main thread before any COM object is created; a balanced
        // CoUninitialize runs from Drop.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        hr.ok()
            .map_err(|err| format!("COM initialization failed: {err}"))?;
        Ok(Self { initialized: true })
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: pairs the successful CoInitializeEx from init.
            unsafe { CoUninitialize() };
        }
    }
}

fn random_tag() -> Result<String, String> {
    // SAFETY: CoCreateGuid writes a fresh GUID into its out parameter on this thread.
    let guid = unsafe { windows::Win32::System::Com::CoCreateGuid() }
        .map_err(|err| format!("cannot generate a random temporary name: {err}"))?;
    let mut tag = format!("{:08x}{:04x}{:04x}", guid.data1, guid.data2, guid.data3);
    for byte in guid.data4 {
        tag.push_str(&format!("{byte:02x}"));
    }
    Ok(tag)
}

fn path_is_reparse_or_symlink(path: &Path) -> Result<bool, String> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(format!("cannot inspect {}: {err}", path.display())),
    };
    if metadata.file_type().is_symlink() {
        return Ok(true);
    }
    let wide = wide_path(path);
    // SAFETY: valid NUL-terminated wide path.
    let attributes = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    if attributes == INVALID_FILE_ATTRIBUTES {
        return Err(format!(
            "cannot read attributes of {}: {}",
            path.display(),
            Error::from_thread()
        ));
    }
    Ok((attributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0)
}

fn safe_remove_tree(path: &Path) -> Result<(), String> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(format!("cannot inspect {}: {err}", path.display())),
    };
    if metadata.file_type().is_symlink() || path_is_reparse_or_symlink(path)? {
        return Err(format!(
            "refusing to recurse into symlink or reparse point {}",
            path.display()
        ));
    }
    if metadata.is_dir() {
        let entries = std::fs::read_dir(path)
            .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
        for entry in entries {
            let entry =
                entry.map_err(|err| format!("cannot read {}: {err}", path.display()))?;
            safe_remove_tree(&entry.path())?;
        }
        std::fs::remove_dir(path)
            .map_err(|err| format!("cannot remove {}: {err}", path.display()))
    } else {
        std::fs::remove_file(path)
            .map_err(|err| format!("cannot remove {}: {err}", path.display()))
    }
}

struct TempDirGuard {
    path: Option<PathBuf>,
}

impl TempDirGuard {
    fn create() -> Result<Self, String> {
        let tag = random_tag()?;
        let path = std::env::temp_dir().join(format!("ada-render-webview2-{tag}"));
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() || path_is_reparse_or_symlink(&path)? {
                    return Err(format!(
                        "temporary WebView2 profile {} is a symlink or reparse point; refusing to use it",
                        path.display()
                    ));
                }
                return Err(format!(
                    "temporary WebView2 profile {} already exists",
                    path.display()
                ));
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(format!(
                    "cannot inspect temporary WebView2 profile {}: {err}",
                    path.display()
                ));
            }
        }
        // Exclusive creation: fails if anything (including a racing symlink) appeared.
        std::fs::create_dir(&path).map_err(|err| {
            format!(
                "cannot create temporary WebView2 profile {}: {err}",
                path.display()
            )
        })?;
        if path_is_reparse_or_symlink(&path)? {
            let _ = std::fs::remove_dir(&path);
            return Err(format!(
                "temporary WebView2 profile {} is a symlink or reparse point; refusing to use it",
                path.display()
            ));
        }
        Ok(Self { path: Some(path) })
    }

    fn path(&self) -> &Path {
        self.path.as_deref().unwrap_or_else(|| Path::new(""))
    }

    fn cleanup_once(&mut self) -> Result<(), String> {
        let Some(path) = self.path.clone() else {
            return Ok(());
        };
        if path_is_reparse_or_symlink(&path)? {
            self.path = None;
            return Err(format!(
                "temporary WebView2 profile {} is a symlink or reparse point; refusing to remove it",
                path.display()
            ));
        }
        match safe_remove_tree(&path) {
            Ok(()) => {
                self.path = None;
                Ok(())
            }
            Err(err) => Err(format!(
                "cannot remove temporary WebView2 profile {}: {err}",
                path.display()
            )),
        }
    }

    fn cleanup(&mut self) -> Result<(), String> {
        let Some(path) = self.path.clone() else {
            return Ok(());
        };
        let mut last_error = String::new();
        for attempt in 0..40 {
            match self.cleanup_once() {
                Ok(()) => return Ok(()),
                Err(err) => {
                    if self.path.is_none() {
                        return Err(err);
                    }
                    last_error = err;
                    if attempt + 1 < 40 {
                        pump_messages();
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        }
        if last_error.is_empty() {
            Err(format!(
                "cannot remove temporary WebView2 profile {}",
                path.display()
            ))
        } else {
            Err(last_error)
        }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = self.cleanup_once();
    }
}

struct Shared {
    error: Option<String>,
    loaded: bool,
    ready: bool,
    cancelled_navigation: bool,
    pdf_mode: bool,
    document_url: String,
}

impl Shared {
    fn new(pdf_mode: bool, document_url: String) -> Self {
        Self {
            error: None,
            loaded: false,
            ready: false,
            cancelled_navigation: false,
            pdf_mode,
            document_url,
        }
    }

    fn fail(&mut self, message: String) {
        if self.error.is_none() {
            self.error = Some(message);
        }
    }
}

fn is_blocked_url(uri: &str) -> bool {
    let lower = uri.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn pump_messages() {
    let mut msg = MSG::default();
    loop {
        // SAFETY: `msg` is a valid MSG buffer and None leaves the queue on this thread.
        let has_message = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool();
        if !has_message {
            break;
        }
        // SAFETY: the message was just removed from this thread's queue.
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn hidden_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: forwards the message to the default window procedure.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

struct WindowGuard(HWND);

impl Drop for WindowGuard {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: the handle was created on this thread and is not used afterwards.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }
}

struct Session {
    controller: Option<ICoreWebView2Controller>,
    webview: Option<ICoreWebView2>,
    hwnd: HWND,
    closed: bool,
}

impl Session {
    fn webview(&self) -> Result<&ICoreWebView2, String> {
        self.webview
            .as_ref()
            .ok_or_else(|| "WebView2 instance is not available".to_owned())
    }

    fn shutdown(&mut self) -> Result<(), String> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        let mut close_error = None;
        if let Some(controller) = self.controller.take() {
            // SAFETY: the controller belongs to this UI thread and is closed once.
            let result = unsafe { controller.Close() };
            drop(controller);
            if let Err(err) = result {
                close_error = Some(format!("WebView2 controller close failed: {err}"));
            }
        }
        self.webview.take();
        let hwnd = self.hwnd;
        self.hwnd = HWND::default();
        if !hwnd.0.is_null() {
            // SAFETY: destroys the hidden window created on this thread.
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        pump_messages();
        match close_error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

struct Setup {
    width: u32,
    height: u32,
    pdf_mode: bool,
    scripts_enabled: bool,
    inject_script: Option<String>,
    url: String,
}

fn wide_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

fn cleaned_windows_path(path: &Path) -> String {
    let raw = path.to_string_lossy().into_owned();
    let mut cleaned = raw.replace('\\', "/");
    if let Some(rest) = cleaned.strip_prefix("//?/UNC/").map(str::to_owned) {
        cleaned = format!("//{rest}");
    } else if let Some(rest) = cleaned.strip_prefix("//?/").map(str::to_owned) {
        cleaned = rest;
    }
    cleaned
}

fn encode_file_url_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for &byte in path.as_bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'.'
            | b'_'
            | b'~'
            | b'/'
            | b':' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn file_url(path: &Path) -> String {
    let encoded = encode_file_url_path(&cleaned_windows_path(path));
    if let Some(rest) = encoded.strip_prefix("//") {
        format!("file://{rest}")
    } else if encoded.starts_with('/') {
        format!("file://{encoded}")
    } else {
        format!("file:///{encoded}")
    }
}

fn wait_cell<T>(
    cell: &Rc<RefCell<Option<Result<T, String>>>>,
    shared: &Rc<RefCell<Shared>>,
    deadline: Instant,
    timeout_message: &str,
) -> Result<T, String> {
    loop {
        pump_messages();
        if let Some(error) = shared.borrow().error.clone() {
            return Err(error);
        }
        if let Some(result) = cell.borrow_mut().take() {
            return result;
        }
        if Instant::now() >= deadline {
            return Err(timeout_message.to_owned());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wait_phase<T>(
    cell: &Rc<RefCell<Option<Result<T, String>>>>,
    shared: &Rc<RefCell<Shared>>,
    deadline: Instant,
    timeout_message: &str,
) -> Result<T, String> {
    loop {
        pump_messages();
        if let Some(error) = shared.borrow().error.clone() {
            return Err(error);
        }
        if let Some(result) = cell.borrow_mut().take() {
            return result;
        }
        if Instant::now() >= deadline {
            return Err(timeout_message.to_owned());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn call_create_environment(
    user_data: PCWSTR,
    handler: &ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler,
) -> windows::core::Result<()> {
    // SAFETY: null browser folder selects the installed runtime, the user data path is valid and
    // NUL-terminated, and the handler is a live COM object kept alive across the call. The build
    // requires MSVC so WebView2LoaderStatic.lib is linked by webview2-com-sys.
    unsafe {
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            user_data,
            None::<&ICoreWebView2EnvironmentOptions>,
            handler,
        )
    }
}

fn create_environment(
    temp: &TempDirGuard,
    shared: &Rc<RefCell<Shared>>,
) -> Result<ICoreWebView2Environment, String> {
    let cell: Rc<RefCell<Option<Result<ICoreWebView2Environment, String>>>> =
        Rc::new(RefCell::new(None));
    let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new({
        let cell = Rc::clone(&cell);
        move |result, environment| {
            let outcome = match (result, environment) {
                (Ok(()), Some(environment)) => Ok(environment),
                (Ok(()), None) => {
                    Err("WebView2 environment creation returned no environment".to_owned())
                }
                (Err(err), _) => {
                    Err(format!("WebView2 environment creation failed: {err}"))
                }
            };
            *cell.borrow_mut() = Some(outcome);
            Ok(())
        }
    }));
    let user_data = wide_path(temp.path());
    call_create_environment(PCWSTR(user_data.as_ptr()), &handler)
        .map_err(|err| format!("CreateCoreWebView2EnvironmentWithOptions failed: {err}"))?;
    let deadline = Instant::now() + Duration::from_secs(15);
    wait_cell(
        &cell,
        shared,
        deadline,
        "timed out waiting for the WebView2 environment (15 s)",
    )
}

fn create_window(width: u32, height: u32) -> Result<(HWND, HINSTANCE), String> {
    // SAFETY: queries the module handle of the current executable.
    let module = unsafe { GetModuleHandleW(None) }
        .map_err(|err| format!("cannot query the module handle: {err}"))?;
    let hinstance = HINSTANCE(module.0);
    let class_name = w!("AdaRenderHiddenWindow");
    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(hidden_window_proc),
        hInstance: hinstance,
        lpszClassName: class_name,
        ..Default::default()
    };
    // SAFETY: registers a window class with a valid class structure and static strings.
    let _ = unsafe { RegisterClassExW(&class) };
    // SAFETY: creates a hidden window (no WS_VISIBLE, never shown or activated).
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("ada-render"),
            WS_POPUP,
            0,
            0,
            width as i32,
            height as i32,
            None,
            None,
            Some(hinstance),
            None,
        )
    }
    .map_err(|err| format!("cannot create hidden window: {err}"))?;
    Ok((hwnd, hinstance))
}

fn fail_event(shared: &Rc<RefCell<Shared>>, message: String) -> windows::core::Result<()> {
    shared.borrow_mut().fail(message);
    Err(Error::from_hresult(E_FAIL))
}

fn apply_blocked_response(
    args: &ICoreWebView2WebResourceRequestedEventArgs,
    env: &ICoreWebView2Environment,
) -> Result<(), String> {
    // SAFETY: the environment is alive for the duration of the web view, and the response body is
    // an empty stream with a literal 403 status.
    let response = unsafe {
        env.CreateWebResourceResponse(
            None::<&IStream>,
            403,
            &HSTRING::from("Forbidden"),
            &HSTRING::from("Content-Type: text/plain\r\n"),
        )
    }
    .map_err(|err| format!("CreateWebResourceResponse failed: {err}"))?;
    // SAFETY: live WebView2 resource-request argument on this UI thread.
    unsafe { args.SetResponse(&response) }.map_err(|err| format!("SetResponse failed: {err}"))
}

fn register_events(
    webview: &ICoreWebView2,
    env: &ICoreWebView2Environment,
    shared: &Rc<RefCell<Shared>>,
) -> Result<(), String> {
    let mut token = 0i64;
    let handler = NavigationStartingEventHandler::create(Box::new({
        let shared = Rc::clone(shared);
        move |_sender, args| {
            let Some(args) = args else {
                return fail_event(
                    &shared,
                    "WebView2 navigation event missing arguments".to_owned(),
                );
            };
            let mut uri_ptr = PWSTR::null();
            // SAFETY: `args` is a live WebView2 navigation argument on this UI thread.
            match unsafe { args.Uri(&mut uri_ptr) } {
                Ok(()) => {}
                Err(err) => {
                    return fail_event(
                        &shared,
                        format!("cannot read WebView2 navigation URI: {err}"),
                    );
                }
            }
            let uri = webview2_com::take_pwstr(uri_ptr);
            let blocked = is_blocked_url(&uri);
            let (pdf_mode, is_document) = {
                let state = shared.borrow();
                (
                    state.pdf_mode,
                    uri.eq_ignore_ascii_case(&state.document_url),
                )
            };
            if blocked {
                // SAFETY: live WebView2 event argument on this UI thread.
                match unsafe { args.SetCancel(true) } {
                    Ok(()) => {
                        let mut state = shared.borrow_mut();
                        state.cancelled_navigation = pdf_mode;
                        if !pdf_mode {
                            state.fail(format!("blocked network navigation to {uri}"));
                        }
                    }
                    Err(err) => {
                        return fail_event(
                            &shared,
                            format!(
                                "could not cancel blocked WebView2 network navigation to {uri}: {err}"
                            ),
                        );
                    }
                }
            } else if is_document || pdf_mode {
                shared.borrow_mut().cancelled_navigation = false;
            } else {
                // SAFETY: live WebView2 event argument on this UI thread.
                match unsafe { args.SetCancel(true) } {
                    Ok(()) => {
                        let mut state = shared.borrow_mut();
                        state.cancelled_navigation = false;
                        state.fail("the HTML navigated away during rendering".to_owned());
                    }
                    Err(err) => {
                        return fail_event(
                            &shared,
                            format!(
                                "could not cancel navigation away from the HTML ({uri}): {err}"
                            ),
                        );
                    }
                }
            }
            Ok(())
        }
    }));
    // SAFETY: registers a live COM event handler on this thread.
    unsafe { webview.add_NavigationStarting(&handler, &mut token) }
        .map_err(|err| format!("cannot register WebView2 navigation snapshot handler: {err}"))?;

    let mut token = 0i64;
    let handler = NavigationCompletedEventHandler::create(Box::new({
        let shared = Rc::clone(shared);
        move |_sender, args| {
            let Some(args) = args else {
                return fail_event(
                    &shared,
                    "WebView2 navigation-completed event missing arguments".to_owned(),
                );
            };
            let mut success = BOOL(0);
            // SAFETY: live WebView2 navigation-completed argument.
            if let Err(err) = unsafe { args.IsSuccess(&mut success) } {
                return fail_event(
                    &shared,
                    format!("cannot read WebView2 navigation result: {err}"),
                );
            }
            if success.as_bool() {
                shared.borrow_mut().loaded = true;
            } else if shared.borrow().cancelled_navigation {
                return Ok(());
            } else {
                let mut status = COREWEBVIEW2_WEB_ERROR_STATUS(0);
                // SAFETY: live WebView2 navigation-completed argument.
                if let Err(err) = unsafe { args.WebErrorStatus(&mut status) } {
                    return fail_event(
                        &shared,
                        format!("cannot read WebView2 navigation error: {err}"),
                    );
                }
                shared.borrow_mut().fail(format!(
                    "the HTML failed to load (WebView2 error {})",
                    status.0
                ));
            }
            Ok(())
        }
    }));
    // SAFETY: registers a live COM event handler on this thread.
    unsafe { webview.add_NavigationCompleted(&handler, &mut token) }
        .map_err(|err| format!("cannot register WebView2 load handler: {err}"))?;

    let mut token = 0i64;
    let handler = ProcessFailedEventHandler::create(Box::new({
        let shared = Rc::clone(shared);
        move |_sender, args| {
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND(0);
            if let Some(args) = args {
                // SAFETY: live WebView2 process-failed argument.
                let _ = unsafe { args.ProcessFailedKind(&mut kind) };
            }
            shared.borrow_mut().fail(format!(
                "the WebView2 process terminated ({})",
                kind.0
            ));
            Ok(())
        }
    }));
    // SAFETY: registers a live COM event handler on this thread.
    unsafe { webview.add_ProcessFailed(&handler, &mut token) }
        .map_err(|err| format!("cannot register WebView2 process handler: {err}"))?;

    let mut token = 0i64;
    let handler = NewWindowRequestedEventHandler::create(Box::new({
        let shared = Rc::clone(shared);
        move |_sender, args| {
            let Some(args) = args else {
                return fail_event(
                    &shared,
                    "WebView2 new-window event missing arguments".to_owned(),
                );
            };
            // SAFETY: live WebView2 new-window argument; handled suppresses the new window.
            match unsafe { args.SetHandled(true) } {
                Ok(()) => Ok(()),
                Err(err) => fail_event(
                    &shared,
                    format!("cannot suppress WebView2 new window: {err}"),
                ),
            }
        }
    }));
    // SAFETY: registers a live COM event handler on this thread.
    unsafe { webview.add_NewWindowRequested(&handler, &mut token) }
        .map_err(|err| format!("cannot register WebView2 new-window handler: {err}"))?;

    let mut token = 0i64;
    let shared_for_requests = Rc::clone(shared);
    let env_for_requests = env.clone();
    let handler = WebResourceRequestedEventHandler::create(Box::new(move |_sender, args| {
        let Some(args) = args else {
            return fail_event(
                &shared_for_requests,
                "WebView2 resource-request event missing arguments".to_owned(),
            );
        };
        // SAFETY: live WebView2 resource-request argument on this UI thread.
        let request = match unsafe { args.Request() } {
            Ok(request) => request,
            Err(err) => {
                let _ = apply_blocked_response(&args, &env_for_requests);
                return fail_event(
                    &shared_for_requests,
                    format!("cannot inspect WebView2 resource request: {err}"),
                );
            }
        };
        let mut uri_ptr = PWSTR::null();
        // SAFETY: live WebView2 request object.
        if let Err(err) = unsafe { request.Uri(&mut uri_ptr) } {
            let _ = apply_blocked_response(&args, &env_for_requests);
            return fail_event(
                &shared_for_requests,
                format!("cannot read WebView2 resource request URI: {err}"),
            );
        }
        let uri = webview2_com::take_pwstr(uri_ptr);
        if !is_blocked_url(&uri) {
            return Ok(());
        }
        match apply_blocked_response(&args, &env_for_requests) {
            Ok(()) => Ok(()),
            Err(err) => fail_event(
                &shared_for_requests,
                format!("cannot block WebView2 network request {uri}: {err}"),
            ),
        }
    }));
    // SAFETY: registers a live COM event handler on this thread.
    unsafe { webview.add_WebResourceRequested(&handler, &mut token) }
        .map_err(|err| format!("cannot register WebView2 resource handler: {err}"))?;
    // SAFETY: installs the wildcard filter for all resource contexts before navigation.
    unsafe {
        webview.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)
    }
    .map_err(|err| format!("cannot filter WebView2 resource requests: {err}"))?;
    Ok(())
}

fn create_session(
    env: &ICoreWebView2Environment,
    setup: &Setup,
    shared: &Rc<RefCell<Shared>>,
) -> Result<Session, String> {
    let (hwnd, _hinstance) = create_window(setup.width, setup.height)?;
    let mut window_guard = WindowGuard(hwnd);

    let cell: Rc<RefCell<Option<Result<ICoreWebView2Controller, String>>>> =
        Rc::new(RefCell::new(None));
    let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new({
        let cell = Rc::clone(&cell);
        move |result, controller| {
            let outcome = match (result, controller) {
                (Ok(()), Some(controller)) => Ok(controller),
                (Ok(()), None) => {
                    Err("WebView2 controller creation returned no controller".to_owned())
                }
                (Err(err), _) => {
                    Err(format!("WebView2 controller creation failed: {err}"))
                }
            };
            *cell.borrow_mut() = Some(outcome);
            Ok(())
        }
    }));
    // SAFETY: creates the controller under the hidden window on this UI thread.
    unsafe { env.CreateCoreWebView2Controller(hwnd, &handler) }
        .map_err(|err| format!("CreateCoreWebView2Controller failed: {err}"))?;
    let deadline = Instant::now() + Duration::from_secs(15);
    let controller = wait_cell(
        &cell,
        shared,
        deadline,
        "timed out waiting for the WebView2 controller (15 s)",
    )?;

    // SAFETY: the controller is live on this UI thread.
    let webview = unsafe { controller.CoreWebView2() }
        .map_err(|err| format!("cannot get the CoreWebView2 instance: {err}"))?;

    let mut session = Session {
        controller: Some(controller.clone()),
        webview: Some(webview.clone()),
        hwnd,
        closed: false,
    };
    window_guard.0 = HWND::default();

    let configure = (|| -> Result<(), String> {
        let controller3 = controller
            .cast::<ICoreWebView2Controller3>()
            .map_err(|err| format!("WebView2 runtime does not provide ICoreWebView2Controller3: {err}"))?;
        // SAFETY: live WebView2 controller on this UI thread.
        unsafe {
            controller3
                .SetRasterizationScale(1.0)
                .map_err(|err| format!("cannot set WebView2 rasterization scale: {err}"))?;
            controller3
                .SetShouldDetectMonitorScaleChanges(false)
                .map_err(|err| format!("cannot configure WebView2 scale detection: {err}"))?;
            controller
                .SetZoomFactor(1.0)
                .map_err(|err| format!("cannot set WebView2 zoom factor: {err}"))?;
            controller
                .SetBounds(RECT {
                    left: 0,
                    top: 0,
                    right: setup.width as i32,
                    bottom: setup.height as i32,
                })
                .map_err(|err| format!("cannot size the WebView2 controller: {err}"))?;
            controller
                .SetIsVisible(true)
                .map_err(|err| format!("cannot make the WebView2 controller visible: {err}"))?;
        }

        // SAFETY: live WebView2 instance on this UI thread.
        let settings = unsafe { webview.Settings() }
            .map_err(|err| format!("cannot read WebView2 settings: {err}"))?;
        // SAFETY: live WebView2 settings object on this UI thread.
        unsafe {
            settings
                .SetIsScriptEnabled(setup.scripts_enabled)
                .map_err(|err| format!("cannot configure WebView2 script setting: {err}"))?;
            settings
                .SetAreDevToolsEnabled(false)
                .map_err(|err| format!("cannot disable WebView2 DevTools: {err}"))?;
            settings
                .SetAreDefaultContextMenusEnabled(false)
                .map_err(|err| format!("cannot disable WebView2 context menus: {err}"))?;
            settings
                .SetAreDefaultScriptDialogsEnabled(false)
                .map_err(|err| format!("cannot disable WebView2 script dialogs: {err}"))?;
            settings
                .SetIsStatusBarEnabled(false)
                .map_err(|err| format!("cannot disable WebView2 status bar: {err}"))?;
            settings
                .SetAreHostObjectsAllowed(false)
                .map_err(|err| format!("cannot disable WebView2 host objects: {err}"))?;
        }

        register_events(&webview, env, shared)?;

        if let Some(script) = setup.inject_script.as_deref() {
            let cell: Rc<RefCell<Option<Result<String, String>>>> = Rc::new(RefCell::new(None));
            let handler = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new({
                let cell = Rc::clone(&cell);
                move |result, id| {
                    let outcome = match result {
                        Ok(()) => Ok(id),
                        Err(err) => Err(format!(
                            "cannot install the WebView2 injection script: {err}"
                        )),
                    };
                    *cell.borrow_mut() = Some(outcome);
                    Ok(())
                }
            }));
            // SAFETY: registers a document-start script on the live WebView2 instance.
            unsafe { webview.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(script), &handler) }
                .map_err(|err| format!("cannot install the WebView2 injection script: {err}"))?;
            let deadline = Instant::now() + Duration::from_secs(15);
            let _script_id = wait_cell(
                &cell,
                shared,
                deadline,
                "timed out installing the WebView2 injection script (15 s)",
            )?;
        }

        // SAFETY: navigates the live WebView2 instance to the local file URL.
        unsafe { webview.Navigate(&HSTRING::from(setup.url.as_str())) }
            .map_err(|err| format!("cannot load HTML in WebView2: {err}"))?;
        Ok(())
    })();

    match configure {
        Ok(()) => Ok(session),
        Err(err) => {
            if let Err(close_error) = session.shutdown() {
                eprintln!("ada-render: warning: {close_error}");
            }
            Err(err)
        }
    }
}

fn with_webview<T>(
    setup: Setup,
    run: impl FnOnce(
        &mut Session,
        &ICoreWebView2Environment,
        &ICoreWebView2,
        Rc<RefCell<Shared>>,
    ) -> Result<T, String>,
) -> Result<T, String> {
    let _com = ComGuard::init()?;
    let mut temp = TempDirGuard::create()?;
    let outcome = (|| -> Result<T, String> {
        let shared = Rc::new(RefCell::new(Shared::new(
            setup.pdf_mode,
            setup.url.clone(),
        )));
        let env = create_environment(&temp, &shared)?;
        let mut session = create_session(&env, &setup, &shared)?;
        let webview = session.webview()?.clone();
        let result = run(&mut session, &env, &webview, Rc::clone(&shared));
        let close = session.shutdown();
        drop(webview);
        match (result, close) {
            (Err(err), Ok(())) => Err(err),
            (Err(err), Err(close_error)) => {
                eprintln!("ada-render: warning: {close_error}");
                Err(err)
            }
            (Ok(_), Err(err)) => Err(err),
            (Ok(value), Ok(())) => Ok(value),
        }
    })();
    let cleanup = temp.cleanup();
    match (outcome, cleanup) {
        (Ok(value), Ok(())) => Ok(value),
        (Ok(_), Err(err)) => Err(err),
        (Err(err), Ok(())) => Err(err),
        (Err(err), Err(cleanup_error)) => {
            eprintln!("ada-render: warning: {cleanup_error}");
            Err(err)
        }
    }
}

fn write_png_file(outdir: &Path, file_index: u32, bytes: &[u8]) -> Result<(), String> {
    let path = outdir.join(format!("frame-{file_index:04}.png"));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|err| format!("cannot create {}: {err}", path.display()))?;
    if let Err(err) = file.write_all(bytes).and_then(|()| file.flush()) {
        drop(file);
        let _ = std::fs::remove_file(&path);
        return Err(format!("cannot write {}: {err}", path.display()));
    }
    Ok(())
}

fn create_memory_stream() -> Result<IStream, String> {
    // SAFETY: allocates a new moveable global for the stream; the stream owns and frees it.
    unsafe { CreateStreamOnHGlobal(HGLOBAL(std::ptr::null_mut()), true) }
        .map_err(|err| format!("cannot create WebView2 capture stream: {err}"))
}

fn read_stream(stream: &IStream) -> Result<Vec<u8>, String> {
    // SAFETY: seeks the live memory stream to the beginning.
    unsafe { stream.Seek(0, STREAM_SEEK_SET, None) }
        .map_err(|err| format!("cannot rewind WebView2 capture stream: {err}"))?;
    let mut out = Vec::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let mut read = 0u32;
        // SAFETY: `buffer` is valid for writes of its length and `read` is a valid out pointer.
        let result = unsafe {
            stream.Read(
                buffer.as_mut_ptr() as *mut c_void,
                buffer.len() as u32,
                Some(&mut read),
            )
        };
        result
            .ok()
            .map_err(|err| format!("cannot read WebView2 capture stream: {err}"))?;
        if read == 0 {
            break;
        }
        out.extend_from_slice(&buffer[..read as usize]);
        if out.len() > 256 * 1024 * 1024 {
            return Err("WebView2 capture stream is too large".to_owned());
        }
    }
    Ok(out)
}

fn frames_inner(
    html: &Path,
    outdir: &Path,
    fps: u32,
    frames: u32,
    width: u32,
    height: u32,
    start: u32,
) -> Result<(), String> {
    let setup = Setup {
        width,
        height,
        pdf_mode: false,
        scripts_enabled: true,
        inject_script: Some(format!("window.__fps = {fps};")),
        url: file_url(html),
    };
    with_webview(setup, move |_session, _env, webview, shared| {
        let deadline = Instant::now() + Duration::from_secs(15);
        let poll_in_flight = Rc::new(Cell::new(false));
        let mut next_poll = Instant::now();
        loop {
            pump_messages();
            if let Some(error) = shared.borrow().error.clone() {
                return Err(error);
            }
            if shared.borrow().ready {
                break;
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(TIMEOUT_MESSAGE_READY.to_owned());
            }
            let loaded = shared.borrow().loaded;
            if loaded && !poll_in_flight.get() && now >= next_poll {
                poll_in_flight.set(true);
                next_poll = now + Duration::from_millis(25);
                let handler = ExecuteScriptCompletedHandler::create(Box::new({
                    let shared = Rc::clone(&shared);
                    let poll_in_flight = Rc::clone(&poll_in_flight);
                    move |result, value| {
                        poll_in_flight.set(false);
                        match result {
                            Ok(()) => {
                                if value.trim() == "true" {
                                    shared.borrow_mut().ready = true;
                                }
                            }
                            Err(err) => {
                                shared
                                    .borrow_mut()
                                    .fail(format!("could not read window.__ready: {err}"));
                            }
                        }
                        Ok(())
                    }
                }));
                // SAFETY: executes a read-only script on the live WebView2 instance.
                if let Err(err) = unsafe {
                    webview.ExecuteScript(&HSTRING::from("window.__ready === true"), &handler)
                } {
                    poll_in_flight.set(false);
                    return Err(format!("could not read window.__ready: {err}"));
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        for completed in 0..frames {
            let index = start + completed;
            let frame_deadline = Instant::now() + Duration::from_secs(15);

            let eval_cell: Rc<RefCell<Option<Result<(), String>>>> =
                Rc::new(RefCell::new(None));
            let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new({
                let eval_cell = Rc::clone(&eval_cell);
                move |result, response| {
                    let outcome = match result {
                        Ok(()) => {
                            if response.contains("\"exceptionDetails\"") {
                                Err(format!("window.__setFrame failed: {response}"))
                            } else {
                                Ok(())
                            }
                        }
                        Err(err) => Err(format!("window.__setFrame failed: {err}")),
                    };
                    *eval_cell.borrow_mut() = Some(outcome);
                    Ok(())
                }
            }));
            let expression = format!(
                "(async function(){{ await window.__setFrame({index}); await new Promise(function(resolve){{ requestAnimationFrame(function(){{ requestAnimationFrame(resolve); }}); }}); return true; }})()"
            );
            let params = format!(
                "{{\"expression\":\"{expression}\",\"awaitPromise\":true,\"returnByValue\":true}}"
            );
            // SAFETY: evaluates the frame script on the live WebView2 instance through CDP.
            if let Err(err) = unsafe {
                webview.CallDevToolsProtocolMethod(
                    w!("Runtime.evaluate"),
                    &HSTRING::from(params),
                    &handler,
                )
            } {
                return Err(format!("window.__setFrame failed: {err}"));
            }
            wait_phase(
                &eval_cell,
                &shared,
                frame_deadline,
                TIMEOUT_MESSAGE_FRAME,
            )?;

            let stream = create_memory_stream()?;
            let capture_cell: Rc<RefCell<Option<Result<(), String>>>> =
                Rc::new(RefCell::new(None));
            let handler = CapturePreviewCompletedHandler::create(Box::new({
                let capture_cell = Rc::clone(&capture_cell);
                move |result| {
                    *capture_cell.borrow_mut() = Some(
                        result.map_err(|err| format!("WebView2 CapturePreview failed: {err}")),
                    );
                    Ok(())
                }
            }));
            // SAFETY: captures the live WebView2 viewport as PNG into the live memory stream.
            if let Err(err) = unsafe {
                webview.CapturePreview(
                    COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
                    &stream,
                    &handler,
                )
            } {
                return Err(format!("WebView2 CapturePreview failed: {err}"));
            }
            wait_phase(
                &capture_cell,
                &shared,
                frame_deadline,
                TIMEOUT_MESSAGE_FRAME,
            )?;

            let png = read_stream(&stream)?;
            if png.is_empty() {
                return Err("WebView2 CapturePreview returned an empty image".to_owned());
            }
            write_png_file(outdir, completed + 1, &png)?;
            println!("frame {}/{}", completed + 1, frames);
            let _ = std::io::stdout().flush();
        }
        Ok(())
    })
}

fn pdf_temp_path(output: &Path) -> Result<PathBuf, String> {
    let parent = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| format!("PDF output {} has no parent directory", output.display()))?;
    let tag = random_tag()?;
    let path = parent.join(format!(".ada-render-{tag}.pdf.tmp"));
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || path_is_reparse_or_symlink(&path)? {
                Err(format!(
                    "temporary PDF path {} is a symlink or reparse point; refusing to use it",
                    path.display()
                ))
            } else {
                Err(format!("temporary PDF path {} already exists", path.display()))
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(path),
        Err(err) => Err(format!(
            "cannot inspect temporary PDF path {}: {err}",
            path.display()
        )),
    }
}

fn remove_path_with_retries(path: &Path, attempts: u32) -> Result<(), String> {
    let mut last_error = String::new();
    for attempt in 0..attempts {
        match path_is_reparse_or_symlink(path) {
            Ok(true) => {
                return Err(format!(
                    "refusing to remove symlink or reparse point {}",
                    path.display()
                ));
            }
            Ok(false) => match std::fs::remove_file(path) {
                Ok(()) => return Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(err) => last_error = format!("cannot remove {}: {err}", path.display()),
            },
            Err(err) => last_error = err,
        }
        if attempt + 1 < attempts {
            pump_messages();
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    if last_error.is_empty() {
        Err(format!("cannot remove temporary PDF {}", path.display()))
    } else {
        Err(last_error)
    }
}

fn finalize_pdf_output(temp: &Path, output: &Path) -> Result<(), String> {
    match path_is_reparse_or_symlink(temp) {
        Ok(false) => {}
        Ok(true) => {
            return Err(format!(
                "temporary PDF path {} is a symlink or reparse point; refusing to write {}",
                temp.display(),
                output.display()
            ));
        }
        Err(err) => {
            if let Err(cleanup) = remove_path_with_retries(temp, 20) {
                eprintln!("ada-render: warning: {cleanup}");
            }
            return Err(err);
        }
    }
    let metadata = match std::fs::symlink_metadata(temp) {
        Ok(metadata) => metadata,
        Err(err) => {
            if let Err(cleanup) = remove_path_with_retries(temp, 20) {
                eprintln!("ada-render: warning: {cleanup}");
            }
            return Err(format!(
                "PDF output {} was not created: {err}",
                output.display()
            ));
        }
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        if let Err(cleanup) = remove_path_with_retries(temp, 20) {
            eprintln!("ada-render: warning: {cleanup}");
        }
        return Err(format!(
            "PDF output {} was not created: temporary path is not a regular file",
            output.display()
        ));
    }
    if metadata.len() == 0 {
        if let Err(cleanup) = remove_path_with_retries(temp, 20) {
            eprintln!("ada-render: warning: {cleanup}");
        }
        return Err(format!("PDF output {} is empty", output.display()));
    }
    let from = wide_path(temp);
    let to = wide_path(output);
    // SAFETY: MoveFileExW with REPLACE_EXISTING replaces the destination atomically on the same
    // volume; both paths are valid NUL-terminated wide strings in the destination directory.
    match unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } {
        Ok(()) => Ok(()),
        Err(err) => {
            if let Err(cleanup) = remove_path_with_retries(temp, 20) {
                eprintln!("ada-render: warning: {cleanup}");
            }
            Err(format!("cannot write {}: {err}", output.display()))
        }
    }
}

fn pdf_inner(html: &Path, output: &Path) -> Result<(), String> {
    let temp_path = pdf_temp_path(output)?;
    let setup = Setup {
        width: 900,
        height: 1200,
        pdf_mode: true,
        scripts_enabled: false,
        inject_script: None,
        url: file_url(html),
    };
    let temp_for_print = temp_path.clone();
    let run_result = with_webview(setup, move |_session, env, webview, shared| {
        let load_deadline = Instant::now() + Duration::from_secs(15);
        loop {
            pump_messages();
            if let Some(error) = shared.borrow().error.clone() {
                return Err(error);
            }
            if shared.borrow().loaded {
                break;
            }
            if Instant::now() >= load_deadline {
                return Err(TIMEOUT_MESSAGE_PDF_LOAD.to_owned());
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        let env6 = env
            .cast::<ICoreWebView2Environment6>()
            .map_err(|err| format!("WebView2 runtime does not provide ICoreWebView2Environment6: {err}"))?;
        // SAFETY: live WebView2 environment on this UI thread.
        let print_settings = unsafe { env6.CreatePrintSettings() }
            .map_err(|err| format!("cannot create WebView2 print settings: {err}"))?;
        let configure = || -> windows::core::Result<()> {
            // SAFETY: live print settings object on this UI thread.
            unsafe {
                print_settings.SetPageWidth(A4_WIDTH_INCHES)?;
                print_settings.SetPageHeight(A4_HEIGHT_INCHES)?;
                print_settings.SetMarginTop(MARGIN_INCHES)?;
                print_settings.SetMarginBottom(MARGIN_INCHES)?;
                print_settings.SetMarginLeft(MARGIN_INCHES)?;
                print_settings.SetMarginRight(MARGIN_INCHES)?;
                print_settings.SetShouldPrintBackgrounds(true)?;
                print_settings.SetShouldPrintSelectionOnly(false)?;
                print_settings.SetShouldPrintHeaderAndFooter(false)?;
                print_settings.SetOrientation(COREWEBVIEW2_PRINT_ORIENTATION_PORTRAIT)?;
            }
            Ok(())
        };
        configure().map_err(|err| format!("cannot configure WebView2 print settings: {err}"))?;

        let webview7 = webview
            .cast::<ICoreWebView2_7>()
            .map_err(|err| format!("WebView2 runtime does not provide ICoreWebView2_7: {err}"))?;
        let print_cell: Rc<RefCell<Option<Result<(), String>>>> = Rc::new(RefCell::new(None));
        let handler = PrintToPdfCompletedHandler::create(Box::new({
            let print_cell = Rc::clone(&print_cell);
            move |result, success| {
                let outcome = match result {
                    Ok(()) if success => Ok(()),
                    Ok(()) => Err("WebView2 PrintToPdf reported failure".to_owned()),
                    Err(err) => Err(format!("WebView2 PrintToPdf failed: {err}")),
                };
                *print_cell.borrow_mut() = Some(outcome);
                Ok(())
            }
        }));
        let temp_wide = wide_path(&temp_for_print);
        // SAFETY: prints the live WebView2 page to the temporary path on this UI thread.
        if let Err(err) = unsafe {
            webview7.PrintToPdf(PCWSTR(temp_wide.as_ptr()), &print_settings, &handler)
        } {
            return Err(format!("WebView2 PrintToPdf failed: {err}"));
        }
        let print_deadline = Instant::now() + Duration::from_secs(15);
        wait_phase(
            &print_cell,
            &shared,
            print_deadline,
            TIMEOUT_MESSAGE_PDF_PRINT,
        )?;
        Ok(())
    });
    match run_result {
        Ok(()) => finalize_pdf_output(&temp_path, output),
        Err(err) => {
            if let Err(cleanup) = remove_path_with_retries(&temp_path, 20) {
                eprintln!("ada-render: warning: {cleanup}");
            }
            Err(err)
        }
    }
}

pub fn render_frames(
    html: &Path,
    outdir: &Path,
    fps: u32,
    frames: u32,
    width: u32,
    height: u32,
    start: u32,
) -> i32 {
    match frames_inner(html, outdir, fps, frames, width, height, start) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("ada-render: {err}");
            1
        }
    }
}

pub fn render_pdf(html: &Path, output: &Path) -> i32 {
    match pdf_inner(html, output) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("ada-render: {err}");
            1
        }
    }
}
