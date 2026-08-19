use DX12Engine::prelude::*;

#[derive(Clone)]
struct SpinComponent {
    Angle: f32,
}

impl Component for SpinComponent {
    fn Name(&self) -> &'static str {
        "Spin"
    }

    fn Update(&mut self, previous_frame: &Self, delta_seconds: f32) {
        self.Angle = previous_frame.Angle + delta_seconds;
    }
}

struct SceneRenderer;

impl SceneRenderer {
    fn New() -> Self {
        Self
    }
}

impl BaseRenderer for SceneRenderer {
    fn Name(&self) -> &str {
        "Scene renderer"
    }

    fn Render(&mut self, scene: &SceneReadOnly, _context: &mut Dx12Context) -> Dx12Result {
        // This is an explicitly read-only published scene. Application-owned
        // game workers can already be producing the next version.
        let _angle = scene
            .QueryObjectsByTag("Spinning object")
            .first()
            .and_then(|object| object.GetComponent::<SpinComponent>())
            .map(|spin| spin.Angle);
        Ok(())
    }
}

fn main() -> Result<(), String> {
    Application::New()?;

    {
        let mut scene = SceneManager::Instance()
            .lock()
            .map_err(|_| "the scene manager mutex is poisoned".to_string())?;
        let object = scene.CreateObject("Spinning object");
        scene
            .CreateComponent(object, SpinComponent { Angle: 0.0 })
            .map_err(|error| error.to_string())?;
    }

    GraphicsManager::Instance()
        .AddRenderer(SceneRenderer::New())
        .map_err(|error| error.to_string())?;

    let application = Application::Get()?;
    application.borrow_mut().Initialize()?;
    application.borrow_mut().Run()
}
