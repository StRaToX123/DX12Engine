use super::component::Component;

#[derive(Clone, Debug, PartialEq)]
pub struct TransformComponent {
    pub Position: [f32; 3],
    pub Rotation: [f32; 3],
    pub Scale: [f32; 3],
}

impl Default for TransformComponent {
    fn default() -> Self {
        Self {
            Position: [0.0, 0.0, 0.0],
            Rotation: [0.0, 0.0, 0.0],
            Scale: [1.0, 1.0, 1.0],
        }
    }
}

impl TransformComponent {
    pub fn SetPosition(&mut self, position: [f32; 3]) {
        self.Position = position;
    }

    pub fn SetRotation(&mut self, rotation: [f32; 3]) {
        self.Rotation = rotation;
    }

    pub fn SetScale(&mut self, scale: [f32; 3]) {
        self.Scale = scale;
    }
}

impl Component for TransformComponent {
    fn Name(&self) -> &'static str {
        "Transform"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn TransformComponentDefaultsToIdentity() {
        let transform = TransformComponent::default();
        assert_eq!(transform.Position, [0.0, 0.0, 0.0]);
        assert_eq!(transform.Scale, [1.0, 1.0, 1.0]);
    }
}
