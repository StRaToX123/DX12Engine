use super::component::Component;

#[derive(Clone, Debug)]
pub struct CameraComponent {
    pub FieldOfViewYRadians: f32,
    pub NearPlane: f32,
    pub FarPlane: f32,
}

impl Default for CameraComponent {
    fn default() -> Self {
        Self {
            FieldOfViewYRadians: 60.0_f32.to_radians(),
            NearPlane: 0.1,
            FarPlane: 10_000.0,
        }
    }
}

impl CameraComponent {
    pub fn SetFieldOfViewYRadians(&mut self, fieldOfViewYRadians: f32) {
        self.FieldOfViewYRadians = fieldOfViewYRadians;
    }

    pub fn SetNearPlane(&mut self, nearPlane: f32) {
        self.NearPlane = nearPlane;
    }

    pub fn SetFarPlane(&mut self, farPlane: f32) {
        self.FarPlane = farPlane;
    }
}

impl Component for CameraComponent {
    fn Name(&self) -> &'static str {
        "Camera"
    }
}
