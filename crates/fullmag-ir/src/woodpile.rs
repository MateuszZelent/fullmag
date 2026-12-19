//! Parametric OCC input. All lengths are SI, with X as the first rod axis.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WoodpileModeIR {
    Union,
    Partition,
    Separate,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WoodpileSpecIR {
    pub layers: u32,
    pub rods_per_layer: u32,
    pub length: f64,
    pub radius: f64,
    pub half_height: f64,
    pub pitch: f64,
    pub axis_spacing: f64,
    pub shell_thickness: f64,
    pub stagger: f64,
    pub mode: WoodpileModeIR,
}

impl Default for WoodpileSpecIR {
    fn default() -> Self {
        Self {
            layers: 2,
            rods_per_layer: 3,
            length: 300e-9,
            radius: 30e-9,
            half_height: 10e-9,
            pitch: 90e-9,
            axis_spacing: 18e-9,
            shell_thickness: 0.0,
            stagger: 0.0,
            mode: WoodpileModeIR::Union,
        }
    }
}

impl WoodpileSpecIR {
    pub fn from_parameters(value: &serde_json::Value) -> Result<Self, String> {
        // ScriptBuilder retains a named CSG leaf's label in geometry_params.
        // Keep the scene untouched and deserialize only its geometric properties.
        let mut parameters = value.clone();
        if let Some(name) = parameters.as_object_mut().and_then(|fields| fields.remove("name")) {
            if !name.as_str().is_some_and(|text| !text.trim().is_empty()) {
                return Err("Invalid Woodpile parameters: name must be a non-empty string".into());
            }
        }
        let spec: Self = serde_json::from_value(parameters)
            .map_err(|error| format!("Invalid Woodpile parameters: {error}"))?;
        spec.validate_parameters()?;
        Ok(spec)
    }

    pub fn validate_parameters(&self) -> Result<(), String> {
        if self.layers == 0 || self.rods_per_layer == 0 {
            return Err("Woodpile layers and rods_per_layer must be positive integers".into());
        }
        for (key, value) in [
            ("length", self.length),
            ("radius", self.radius),
            ("half_height", self.half_height),
            ("pitch", self.pitch),
            ("axis_spacing", self.axis_spacing),
        ] {
            if !value.is_finite() || value <= 0.0 {
                return Err(format!("Woodpile {key} must be finite and positive"));
            }
        }
        if !self.stagger.is_finite() {
            return Err("Woodpile stagger must be finite".into());
        }
        if self.length <= 2.0 * self.radius {
            return Err("Woodpile length must exceed twice the radius".into());
        }
        if self.rods_per_layer > 1 && self.pitch <= 2.0 * self.radius {
            return Err("Woodpile pitch must leave parallel rods disjoint".into());
        }
        if self.layers > 2 && self.axis_spacing <= self.half_height {
            return Err("Woodpile only supports intersections of adjacent layers".into());
        }
        let offset = if self.layers > 2 { self.stagger.abs() } else { 0.0 };
        let reach = f64::from(self.rods_per_layer - 1) * self.pitch / 2.0 + offset;
        let ratio = self.axis_spacing / (2.0 * self.half_height);
        let half_width = if ratio < 1.0 - 1e-14 {
            self.radius * ((1.0 - ratio) * (1.0 + ratio)).sqrt()
        } else {
            0.0
        };
        if self.layers > 1 && reach + half_width > self.length / 2.0 - self.radius {
            return Err("Woodpile crossings must lie on the straight spans of both rods".into());
        }
        let limit = self.radius.min(self.half_height).powi(2) / self.radius.max(self.half_height);
        if !(0.0..limit).contains(&self.shell_thickness) {
            return Err("Woodpile shell_thickness must be nonnegative and below the minimum radius of curvature".into());
        }
        Ok(())
    }

    /// Singular positions can be inspected while editing, but cannot be meshed.
    pub fn validate_topology(&self) -> Result<(), String> {
        self.validate_parameters()?;
        if u64::from(self.layers) * u64::from(self.rods_per_layer)
            > crate::MAX_ARRAY_INSTANCES_FEM_OCC as u64
        {
            return Err(format!(
                "Woodpile exceeds the FEM OCC limit of {} rods",
                crate::MAX_ARRAY_INSTANCES_FEM_OCC
            ));
        }
        if self.layers == 1 {
            return Ok(());
        }
        let tangent = |diameter: f64| {
            (self.axis_spacing - diameter).abs() <= 1e-14 * self.axis_spacing.max(diameter)
        };
        if tangent(2.0 * self.half_height) {
            return Err("Woodpile tangent contact is singular. Specify a gap or positive overlap.".into());
        }
        if self.mode == WoodpileModeIR::Separate && self.axis_spacing < 2.0 * self.half_height {
            return Err("Woodpile separate mode requires a gap. Select partition or union.".into());
        }
        if self.shell_thickness > 0.0 && tangent(2.0 * (self.half_height - self.shell_thickness)) {
            return Err("Woodpile inner cores are tangent. Change axis_spacing or shell_thickness.".into());
        }
        Ok(())
    }

    pub fn bounds(&self) -> Option<([f64; 3], [f64; 3])> {
        self.validate_parameters().ok()?;
        let z = f64::from(self.layers - 1) * self.axis_spacing / 2.0 + self.half_height;
        let span = f64::from(self.rods_per_layer - 1) * self.pitch / 2.0 + self.radius;
        let mut low = [-self.length / 2.0, -span, -z];
        let mut high = [self.length / 2.0, span, z];
        // X/Y positions repeat after four layers. The outermost axes set Z.
        for layer in 1..self.layers.min(4) {
            let along = (layer % 2) as usize;
            let across = 1 - along;
            let shift = if layer >= 2 { self.stagger } else { 0.0 };
            low[along] = low[along].min(-self.length / 2.0);
            high[along] = high[along].max(self.length / 2.0);
            low[across] = low[across].min(shift - span);
            high[across] = high[across].max(shift + span);
        }
        low.iter().chain(&high).all(|value| value.is_finite()).then_some((low, high))
    }
}
