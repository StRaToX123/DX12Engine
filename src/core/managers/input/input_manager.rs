use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    sync::{Mutex, OnceLock},
};

use windows::Win32::{
    Foundation::{LPARAM, WPARAM},
    UI::WindowsAndMessaging::{
        WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN,
        WM_MBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyboardKey {
    Backspace,
    Tab,
    Enter,
    Shift,
    Control,
    Alt,
    Escape,
    Space,
    Left,
    Up,
    Right,
    Down,
    Delete,

    Digit(u8),    // 0–9
    Letter(char), // A–Z
    Function(u8), // F1–F24
    Other(u32),
}

impl From<u32> for KeyboardKey {
    fn from(code: u32) -> Self {
        match code {
            0x08 => Self::Backspace,
            0x09 => Self::Tab,
            0x0D => Self::Enter,
            0x10 => Self::Shift,
            0x11 => Self::Control,
            0x12 => Self::Alt,
            0x1B => Self::Escape,
            0x20 => Self::Space,
            0x25 => Self::Left,
            0x26 => Self::Up,
            0x27 => Self::Right,
            0x28 => Self::Down,
            0x2E => Self::Delete,

            0x30..=0x39 => Self::Digit((code - 0x30) as u8),

            0x41..=0x5A => Self::Letter(char::from_u32(code as u32).unwrap()),

            0x70..=0x87 => Self::Function((code - 0x6F) as u8),

            _ => Self::Other(code),
        }
    }
}

pub struct InputManagerState {
    pressedKeyboardKeys: HashSet<KeyboardKey>,
    pressedMouseButtons: HashSet<MouseButton>,
    mousePosition: [i32; 2],
}

impl InputManagerState {
    pub fn New() -> Self {
        Self {
            pressedKeyboardKeys: HashSet::new(),
            pressedMouseButtons: HashSet::new(),
            mousePosition: [0, 0],
        }
    }
}

pub struct InputManagerCallbacks {
    onKeyboardKeyPressedCallbacks: HashMap<KeyboardKey, Vec<Box<dyn FnMut() -> bool + Send>>>,
    onKeyboardKeyReleasedCallbacks: HashMap<KeyboardKey, Vec<Box<dyn FnMut() -> bool + Send>>>,
    onMouseButtonPressedCallbacks: HashMap<MouseButton, Vec<Box<dyn FnMut() -> bool + Send>>>,
    onMouseButtonReleasedCallbacks: HashMap<MouseButton, Vec<Box<dyn FnMut() -> bool + Send>>>,
    onMouseMoveCallbacks: Vec<Box<dyn FnMut() -> bool + Send>>,
}

impl InputManagerCallbacks {
    pub fn New() -> Self {
        Self {
            onKeyboardKeyPressedCallbacks: HashMap::new(),
            onKeyboardKeyReleasedCallbacks: HashMap::new(),
            onMouseButtonPressedCallbacks: HashMap::new(),
            onMouseButtonReleasedCallbacks: HashMap::new(),
            onMouseMoveCallbacks: Vec::new(),
        }
    }
}

pub struct InputManager {
    state: RefCell<InputManagerState>,
    callbacks: RefCell<InputManagerCallbacks>,
}

impl Default for InputManager {
    fn default() -> Self {
        Self::New()
    }
}

impl InputManager {
    pub fn Instance() -> &'static Mutex<Self> {
        static MANAGER: OnceLock<Mutex<InputManager>> = OnceLock::new();
        MANAGER.get_or_init(|| Mutex::new(InputManager::New()))
    }

    pub fn New() -> Self {
        Self {
            state: RefCell::new(InputManagerState::New()),
            callbacks: RefCell::new(InputManagerCallbacks::New()),
        }
    }

    pub(crate) fn PressKeyboardKey(&mut self, key: KeyboardKey) {
        if self.state.borrow_mut().pressedKeyboardKeys.insert(key) {
            if let Some(callbacks) = self
                .callbacks
                .borrow_mut()
                .onKeyboardKeyPressedCallbacks
                .get_mut(&key)
            {
                callbacks.retain_mut(|callback| callback())
            }
        }
    }

    pub(crate) fn ReleaseKeyboardKey(&mut self, key: KeyboardKey) {
        if self.state.borrow_mut().pressedKeyboardKeys.remove(&key) {
            if let Some(callbacks) = self
                .callbacks
                .borrow_mut()
                .onKeyboardKeyReleasedCallbacks
                .get_mut(&key)
            {
                callbacks.retain_mut(|callback| callback())
            }
        }
    }

    pub fn RegisterOnKeyPressedCallback<F>(&mut self, key: KeyboardKey, callback: F)
    where
        F: FnMut() -> bool + Send + 'static,
    {
        self.callbacks
            .borrow_mut()
            .onKeyboardKeyPressedCallbacks
            .entry(key)
            .or_insert_with(Vec::new)
            .push(Box::new(callback));
    }

    pub fn RegisterOnKeyReleasedCallback<F>(&mut self, key: KeyboardKey, callback: F)
    where
        F: FnMut() -> bool + Send + 'static,
    {
        self.callbacks
            .borrow_mut()
            .onKeyboardKeyReleasedCallbacks
            .entry(key)
            .or_insert_with(Vec::new)
            .push(Box::new(callback));
    }

    pub fn IsKeyboardKeyPressed(&self, key: KeyboardKey) -> bool {
        self.state.borrow().pressedKeyboardKeys.contains(&key)
    }

    pub fn IsMouseButtonPressed(&self, button: MouseButton) -> bool {
        self.state.borrow().pressedMouseButtons.contains(&button)
    }

    pub fn MousePosition(&self) -> [i32; 2] {
        self.state.borrow().mousePosition
    }

    pub(crate) fn PressMouseButton(&mut self, button: MouseButton) {
        if self.state.borrow_mut().pressedMouseButtons.insert(button) {
            if let Some(callbacks) = self
                .callbacks
                .borrow_mut()
                .onMouseButtonPressedCallbacks
                .get_mut(&button)
            {
                callbacks.retain_mut(|callback| callback())
            }
        }
    }

    pub(crate) fn ReleaseMouseButton(&mut self, button: MouseButton) {
        if self.state.borrow_mut().pressedMouseButtons.remove(&button) {
            if let Some(callbacks) = self
                .callbacks
                .borrow_mut()
                .onMouseButtonReleasedCallbacks
                .get_mut(&button)
            {
                callbacks.retain_mut(|callback| callback())
            }
        }
    }

    pub fn RegisterOnMouseButtonPressedCallback<F>(&mut self, button: MouseButton, callback: F)
    where
        F: FnMut() -> bool + Send + 'static,
    {
        self.callbacks
            .borrow_mut()
            .onMouseButtonPressedCallbacks
            .entry(button)
            .or_insert_with(Vec::new)
            .push(Box::new(callback));
    }

    pub fn RegisterOnMouseButtonReleasedCallback<F>(&mut self, button: MouseButton, callback: F)
    where
        F: FnMut() -> bool + Send + 'static,
    {
        if self.state.borrow_mut().pressedMouseButtons.remove(&button) {
            self.callbacks
                .borrow_mut()
                .onMouseButtonReleasedCallbacks
                .entry(button)
                .or_insert_with(Vec::new)
                .push(Box::new(callback));
        }
    }

    pub(crate) fn MoveMouse(&mut self, [x, y]: [i32; 2]) {
        self.state.borrow_mut().mousePosition = [x, y];
        self.callbacks
            .borrow_mut()
            .onMouseMoveCallbacks
            .retain_mut(|callback| callback())
    }

    pub fn RegisterOnMouseMoveCallback<F>(&mut self, callback: F)
    where
        F: FnMut() -> bool + Send + 'static,
    {
        self.callbacks
            .borrow_mut()
            .onMouseMoveCallbacks
            .push(Box::new(callback));
    }

    pub(crate) fn ProcessWindowMessage(&mut self, message: u32, wparam: WPARAM, lparam: LPARAM) {
        match message {
            WM_KEYDOWN | WM_SYSKEYDOWN => self.PressKeyboardKey(KeyboardKey::from(wparam.0 as u32)),
            WM_KEYUP | WM_SYSKEYUP => self.ReleaseKeyboardKey(KeyboardKey::from(wparam.0 as u32)),
            WM_LBUTTONDOWN => self.PressMouseButton(MouseButton::Left),
            WM_RBUTTONDOWN => self.PressMouseButton(MouseButton::Right),
            WM_MBUTTONDOWN => self.PressMouseButton(MouseButton::Middle),
            WM_LBUTTONUP => self.ReleaseMouseButton(MouseButton::Left),
            WM_RBUTTONUP => self.ReleaseMouseButton(MouseButton::Right),
            WM_MBUTTONUP => self.ReleaseMouseButton(MouseButton::Middle),
            WM_MOUSEMOVE => {
                let packed = lparam.0 as u32;
                let x = (packed & 0xffff) as i16 as i32;
                let y = ((packed >> 16) & 0xffff) as i16 as i32;
                self.MoveMouse([x, y]);
            }
            WM_KILLFOCUS => {
                self.state.borrow_mut().pressedKeyboardKeys.clear();
                self.state.borrow_mut().pressedMouseButtons.clear();
                self.callbacks
                    .borrow_mut()
                    .onKeyboardKeyReleasedCallbacks
                    .iter_mut()
                    .for_each(|callbacks| {
                        callbacks.1.retain_mut(|callback| callback());
                    });

                self.callbacks
                    .borrow_mut()
                    .onMouseButtonPressedCallbacks
                    .iter_mut()
                    .for_each(|callbacks| {
                        callbacks.1.retain_mut(|callback| callback());
                    });
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn TracksHeldAndEdgeTriggeredKeys() {
        let mut input = InputManager::New();
        input.PressKeyboardKey(KeyboardKey::Letter('w'));
        assert!(input.IsKeyboardKeyPressed(KeyboardKey::Letter('w')));
    }
}
