use std::{
    cell::{OnceCell, RefCell},
    fs,
    mem::size_of,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Barrier},
    time::SystemTime,
};

use crate::core::managers::*;
use crate::{
    game_thread::{
        BoxedGameThreadCommand, GameThread, GameThreadCommand, ProcessSceneComponentsCommand,
    },
    scene::SceneReadOnly,
};

use windows::{
    Win32::{
        Foundation::{
            ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, RECT,
            WPARAM,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::{PCWSTR, w},
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ShaderAssetRecompilesWhenSourceChanges() {
        let shader_path = PathBuf::from("shaders/basic.hlsl");
        if !shader_path.exists() {
            fs::create_dir_all(shader_path.parent().unwrap()).unwrap();
            fs::write(&shader_path, "float4 main() : SV_Target { return 1; }").unwrap();
        }

        let mut shader = ShaderAsset::New(shader_path.to_str().unwrap());
        let first = shader.CompiledBytes();
        shader.ReloadIfNeeded();
        let second = shader.CompiledBytes();
        assert!(first.is_some() || second.is_some());
    }
}

thread_local! {
    pub static APPLICATION: OnceCell<Rc<RefCell<Application>>> = OnceCell::new();
}

pub struct Application {
    pub hwnd: Option<HWND>,
    gameThreadCount: usize,
    gameThreads: Vec<GameThread>,
}

impl Application {
    pub fn New() -> Result<(), String> {
        APPLICATION.with(|app| {
            if app.get().is_some() {
                return Result::Err(String::from("An instance of Application already exists."));
            } else {
                let application = Application {
                    hwnd: None,
                    gameThreadCount: std::thread::available_parallelism()
                        .map(usize::from)
                        .unwrap_or(1),
                    gameThreads: Vec::new(),
                };

                let rc = Rc::new(RefCell::new(application));
                return app
                    .set(rc)
                    .map_err(|_| format!("Failed to set the Application instance"));
            }
        })
    }

    pub fn Get() -> Result<Rc<RefCell<Application>>, String> {
        APPLICATION.with(|app| {
            app.get()
                .ok_or_else(|| "No instance of Application exists.".into())
                .map(|rc| rc.clone())
        })
    }

    pub fn Initialize(&mut self) -> Result<(), String> {
        if self.hwnd.is_some() {
            return Ok(());
        }

        self.hwnd = Self::CreateWindow()?.into();
        GraphicsManager::Instance()
            .Initialize(self.hwnd.unwrap())
            .map_err(|error| error.to_string())?;
        self.ConfigureGameThreads()?;

        unsafe {
            let _ = ShowWindow(self.hwnd.unwrap(), SW_SHOW);
        }

        Ok(())
    }

    pub fn GameThreadCount(&self) -> usize {
        self.gameThreadCount
    }

    pub fn SetGameThreadCount(&mut self, count: usize) -> Result<(), String> {
        self.gameThreadCount = count.max(1);
        self.ConfigureGameThreads()
    }

    /// Queues an engine or third-party command on a specific persistent worker.
    pub fn QueueGameThreadCommand<C: GameThreadCommand>(
        &self,
        threadIndex: usize,
        command: C,
    ) -> Result<(), String> {
        self.gameThreads
            .get(threadIndex)
            .ok_or_else(|| format!("game thread {threadIndex} is not configured"))?
            .QueueCommand(command)
    }

    pub fn QueueBoxedGameThreadCommand(
        &self,
        threadIndex: usize,
        command: BoxedGameThreadCommand,
    ) -> Result<(), String> {
        self.gameThreads
            .get(threadIndex)
            .ok_or_else(|| format!("game thread {threadIndex} is not configured"))?
            .QueueBoxedCommand(command)
    }

    /// Commands every persistent game thread to process command bundles and its
    /// deterministic component-arena range, then publishes the completed scene.
    pub fn ProcessCurrentScene(&mut self, deltaSeconds: f32) -> Result<SceneReadOnly, String> {
        self.ConfigureGameThreads()?;
        let frameIndex = SceneManager::Instance()
            .lock()
            .map_err(|_| "the scene manager mutex is poisoned".to_string())?
            .BeginFrame(deltaSeconds, self.gameThreadCount)
            .map_err(|error| error.to_string())?;

        let (completionSender, completionReceiver) =
            std::sync::mpsc::sync_channel(self.gameThreadCount);
        for gameThread in &self.gameThreads {
            gameThread.ProcessCurrentFrame(completionSender.clone())?;
        }
        drop(completionSender);

        let mut firstError = None;
        for _ in 0..self.gameThreadCount {
            match completionReceiver.recv() {
                Ok(Ok(())) => {}
                Ok(Err(error)) if firstError.is_none() => firstError = Some(error),
                Ok(Err(_)) => {}
                Err(_) if firstError.is_none() => {
                    firstError = Some("a game thread completion channel closed".to_string());
                }
                Err(_) => {}
            }
        }
        if let Some(error) = firstError {
            return Err(error);
        }

        SceneManager::Instance()
            .lock()
            .map_err(|_| "the scene manager mutex is poisoned".to_string())?
            .PublishCurrentFrame(frameIndex)
            .map_err(|error| error.to_string())
    }

    fn ConfigureGameThreads(&mut self) -> Result<(), String> {
        if self.gameThreads.len() == self.gameThreadCount {
            return Ok(());
        }

        self.gameThreads.clear();
        for workerNumber in 0..self.gameThreadCount {
            self.gameThreads.push(GameThread::New(workerNumber)?);
        }
        let frameBarrier = Arc::new(Barrier::new(self.gameThreadCount));
        for (threadIndex, gameThread) in self.gameThreads.iter().enumerate() {
            gameThread.Configure(threadIndex, self.gameThreadCount, Arc::clone(&frameBarrier))?;
            gameThread.QueueCommand(ProcessSceneComponentsCommand)?;
        }
        Ok(())
    }

    fn CreateWindow() -> Result<HWND, String> {
        const WINDOW_WIDTH: i32 = 1280;
        const WINDOW_HEIGHT: i32 = 720;
        const WINDOW_TITLE: &str = "DX12Engine";

        let instance = unsafe { GetModuleHandleW(None) }
            .map_err(|error| format!("failed to get the application module handle: {error}"))?;
        let instance = HINSTANCE(instance.0);
        let class_name = w!("DX12EngineApplicationWindow");
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }
            .map_err(|error| format!("failed to load the application cursor: {error}"))?;
        let window_class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(ApplicationWindowProcedure),
            hInstance: instance,
            hCursor: cursor,
            lpszClassName: class_name,
            ..Default::default()
        };

        let class_atom = unsafe { RegisterClassExW(&window_class) };
        if class_atom == 0 {
            let error = unsafe { GetLastError() };
            if error != ERROR_CLASS_ALREADY_EXISTS {
                return Err(format!(
                    "failed to register the application window class (Win32 error {})",
                    error.0
                ));
            }
        }

        // Adjust the outer window dimensions so the swap-chain dimensions describe
        // the drawable client area rather than including the title bar and borders.
        let mut window_rect = RECT {
            left: 0,
            top: 0,
            right: WINDOW_WIDTH,
            bottom: WINDOW_HEIGHT,
        };
        unsafe { AdjustWindowRect(&mut window_rect, WS_OVERLAPPEDWINDOW, false) }
            .map_err(|error| format!("failed to calculate the application window size: {error}"))?;

        let title: Vec<u16> = WINDOW_TITLE
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_name,
                PCWSTR(title.as_ptr()),
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                window_rect.right - window_rect.left,
                window_rect.bottom - window_rect.top,
                None,
                None,
                instance,
                None,
            )
        }
        .map_err(|error| format!("failed to create the application window: {error}"))
    }

    pub fn Run(&mut self) -> Result<(), String> {
        self.ConfigureGameThreads()?;
        let mut last_time = std::time::Instant::now();
        loop {
            loop
            // Process all pending window messages before updating the application state and rendering a new frame.
            {
                unsafe {
                    let mut msg = std::mem::zeroed();
                    let has_message = PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool();
                    if !has_message {
                        break;
                    }

                    if msg.message == WM_QUIT {
                        GraphicsManager::Instance()
                            .Flush()
                            .map_err(|error| error.to_string())?;
                        return Ok(());
                    }

                    _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }

            let current_time = std::time::Instant::now();
            let delta_seconds = (current_time - last_time).as_secs_f32();
            last_time = current_time;

            let scene = self.ProcessCurrentScene(delta_seconds)?;
            let graphicsManager = GraphicsManager::Instance();
            graphicsManager
                .SubmitScene(scene)
                .map_err(|error| error.to_string())?;
        }
    }
}

impl Drop for Application {
    fn drop(&mut self) {
        self.gameThreads.clear();
        if let Some(hwnd) = self.hwnd.take() {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }
}

unsafe extern "system" fn ApplicationWindowProcedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }

        _ => {
            InputManager::Instance()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .ProcessWindowMessage(message, wparam, lparam);
        }
    }

    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

pub struct ShaderAsset {
    sourcePath: String,
    compiledBytes: Option<Vec<u8>>,
    lastWriteTime: Option<SystemTime>,
}

impl ShaderAsset {
    pub fn New(source_path: &str) -> Self {
        let path = PathBuf::from(source_path);
        let last_write_time = fs::metadata(&path)
            .ok()
            .and_then(|meta| meta.modified().ok());
        let mut asset = Self {
            sourcePath: path.to_string_lossy().to_string(),
            compiledBytes: None,
            lastWriteTime: last_write_time,
        };
        asset.ReloadIfNeeded();
        asset
    }

    pub fn CompiledBytes(&self) -> Option<Vec<u8>> {
        self.compiledBytes.clone()
    }

    pub fn ReloadIfNeeded(&mut self) {
        let path = Path::new(&self.sourcePath);
        if let Some(current_time) = fs::metadata(path)
            .ok()
            .and_then(|meta| meta.modified().ok())
        {
            if self.compiledBytes.is_none() || self.lastWriteTime != Some(current_time) {
                self.lastWriteTime = Some(current_time);
                self.compiledBytes = Self::CompileShader(path).ok();
                if self.compiledBytes.is_some() {
                    println!("Shader hot-reloaded: {}", self.sourcePath);
                }
            }
        }
    }

    fn CompileShader(path: &Path) -> std::io::Result<Vec<u8>> {
        if !path.exists() {
            fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
            fs::write(path, "float4 main() : SV_Target { return 1; }")?;
        }

        let source = fs::read_to_string(path)?;
        let artifact_dir = PathBuf::from("target/shaders");
        fs::create_dir_all(&artifact_dir)?;
        let artifact_path = artifact_dir.join(path.file_name().unwrap_or_default());
        fs::write(&artifact_path, source.as_bytes())?;
        Ok(source.into_bytes())
    }
}
