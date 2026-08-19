use super::component::Component;

#[derive(Clone, Debug)]
pub struct LightComponent {
    pub Color: [f32; 3],
    pub Intensity: f32,
}

impl Default for LightComponent {
    fn default() -> Self {
        Self {
            Color: [1.0, 1.0, 1.0],
            Intensity: 1.0,
        }
    }
}

impl LightComponent {
    pub fn SetColor(&mut self, color: [f32; 3]) {
        self.Color = color;
    }

    pub fn SetIntensity(&mut self, intensity: f32) {
        self.Intensity = intensity;
    }
}

impl Component for LightComponent {
    fn Name(&self) -> &'static str {
        "Light"
    }
}
